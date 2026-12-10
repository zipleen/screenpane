// SPDX-License-Identifier: AGPL-3.0-or-later
//! screenpane-render: turns decoded tiles (Y, Cb, Cr planes, 4:4:4, one byte per sample) into one RGBA image and
//! copies it into a swapchain image.
//!
//! Flow per update: the CPU copies changed tiles into a mapped staging buffer; a command buffer copies them into
//! three R8 plane images, a compute shader converts the changed tiles to RGBA8 (BT.709, full range), and the tiles
//! the target image does not have yet are copied into it. The target ends in `COLOR_ATTACHMENT_OPTIMAL` (what
//! OpenXR expects on release). A swapchain has several images, so the converter remembers, per target image,
//! which tiles changed since that image was last written. Only changed tiles cost GPU time (two 4K displays are
//! 8 tiles; converting the whole 7680x2160 canvas for every update was over the 11 ms of a 90 Hz frame).
//! One update at a time: `begin_update` waits for the previous one (simple; M1).

use std::io::Cursor;

use anyhow::{Context, Result, bail};
use ash::vk;

pub mod cpu;
pub mod headless;
pub mod menu;

static SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/yuv444_to_rgb.comp.spv"));

/// The Vulkan objects the renderer needs. Made by the XR side (OpenXR chooses the instance and device).
#[derive(Clone)]
pub struct VkContext {
    pub instance: ash::Instance,
    pub physical_device: vk::PhysicalDevice,
    pub device: ash::Device,
    pub queue: vk::Queue,
    pub queue_family_index: u32,
}

impl VkContext {
    fn memory_type(&self, bits: u32, flags: vk::MemoryPropertyFlags) -> Result<u32> {
        let props = unsafe { self.instance.get_physical_device_memory_properties(self.physical_device) };
        (0..props.memory_type_count)
            .find(|&i| bits & (1 << i) != 0 && props.memory_types[i as usize].property_flags.contains(flags))
            .with_context(|| format!("no Vulkan memory type with {flags:?}"))
    }
}

/// One column of the canvas: one Mac display, a stack of horizontal tiles of the same size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Column {
    /// Width of the column and of its tiles, in pixels.
    pub width: u32,
    /// Coded height of one tile (Apple: 544 at 2160, 432 at 1696, with padded rows).
    pub tile_height: u32,
    pub tiles: u32,
    /// Visible height (Apple: 2160 at 4K). At most `tiles * tile_height`.
    pub height: u32,
}

/// Columns the canvas can have (Mac displays): two Macs with two displays each (ADR 0011).
pub const MAX_COLUMNS: usize = 4;

/// Geometry of the tiled canvas: columns side by side (one per Mac display), each a stack of tiles. The
/// displays can have different sizes (the user picks each one's mode on the Mac): the canvas is as wide as both
/// and as high as the higher one; a lower column leaves rows at its bottom unused. Tiles are numbered column by
/// column: display 1's first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CanvasLayout {
    cols: [Column; MAX_COLUMNS],
    n: usize,
}

impl CanvasLayout {
    /// `columns` columns of the same size (`tiles` in all columns together).
    pub fn uniform(width: u32, tile_height: u32, tiles: u32, height: u32, columns: u32) -> Self {
        let n = (columns.max(1) as usize).min(MAX_COLUMNS);
        let c = Column { width, tile_height, tiles: tiles / n as u32, height };
        Self::new(&vec![c; n]).unwrap_or(Self { cols: [c; MAX_COLUMNS], n })
    }

    /// The canvas from its columns, left to right. None if there are none, too many, or one is empty.
    pub fn new(columns: &[Column]) -> Option<Self> {
        if columns.is_empty() || columns.len() > MAX_COLUMNS
            || columns.iter().any(|c| c.width == 0 || c.tile_height == 0 || c.tiles == 0 || c.height == 0
                || c.height > c.tiles * c.tile_height)
        {
            return None;
        }
        let mut cols = [Column::default(); MAX_COLUMNS];
        cols[..columns.len()].copy_from_slice(columns);
        Some(Self { cols, n: columns.len() })
    }

    pub fn columns(&self) -> &[Column] {
        &self.cols[..self.n]
    }
    /// Tiles in all columns.
    pub fn tiles(&self) -> u32 {
        self.columns().iter().map(|c| c.tiles).sum()
    }
    /// Width of the whole canvas (all columns), in pixels.
    pub fn canvas_width(&self) -> u32 {
        self.columns().iter().map(|c| c.width).sum()
    }
    /// Height of the canvas: the highest column.
    pub fn height(&self) -> u32 {
        self.columns().iter().map(|c| c.height).max().unwrap_or(0)
    }
    /// Where column `i` is in the canvas: x, y, width, visible height.
    pub fn column_rect(&self, i: usize) -> Option<(u32, u32, u32, u32)> {
        let c = self.columns().get(i)?;
        let x = self.columns()[..i].iter().map(|c| c.width).sum();
        Some((x, 0, c.width, c.height))
    }
    fn plane_height(&self) -> u32 {
        self.columns().iter().map(|c| c.tiles * c.tile_height).max().unwrap_or(0)
    }
    /// Bytes of one tile's plane in the staging buffer (the biggest tile's: every tile gets the same room).
    fn slot_bytes(&self) -> usize {
        self.columns().iter().map(|c| c.width as usize * c.tile_height as usize).max().unwrap_or(0)
    }
    /// Bytes of one plane in the staging buffer: every tile, one after the other.
    fn plane_bytes(&self) -> usize {
        self.tiles() as usize * self.slot_bytes()
    }
    /// Column of tile `t`, its row in the column, and the column's x.
    fn locate(&self, t: u32) -> Option<(&Column, u32, u32)> {
        let (mut first, mut x) = (0, 0);
        for c in self.columns() {
            if t < first + c.tiles {
                return Some((c, t - first, x));
            }
            first += c.tiles;
            x += c.width;
        }
        None
    }
    /// Where tile `t` goes in the plane images, and its coded size.
    fn tile_place(&self, t: u32) -> Option<(u32, u32, u32, u32)> {
        self.locate(t).map(|(c, row, x)| (x, row * c.tile_height, c.width, c.tile_height))
    }
    /// The visible part of tile `t` in the canvas: origin and size. None if the tile is all padding.
    fn tile_rect(&self, t: u32) -> Option<(u32, u32, u32, u32)> {
        let (c, row, x) = self.locate(t)?;
        let y = row * c.tile_height;
        (y < c.height).then(|| (x, y, c.width, c.tile_height.min(c.height - y)))
    }
}

/// A target image (one of a swapchain's images, or one display's image) and the tiles it does not have yet.
struct Target {
    image: vk::Image,
    stale: Vec<bool>,
    /// Written at least once: it is in `layout` and holds the other tiles.
    written: bool,
    /// The layout the last submit left it in.
    layout: vk::ImageLayout,
}

/// Where a submit copies the converted tiles: `image` holds the canvas rectangle `rect` (x, y, width, height),
/// its top left corner at (0, 0) of the image.
#[derive(Clone, Copy, Debug)]
pub struct Dest {
    pub image: vk::Image,
    pub rect: (u32, u32, u32, u32),
}

/// One plane of a decoded tile: `height` rows of `width` bytes, `stride` bytes apart.
pub struct PlaneData<'a> {
    pub data: &'a [u8],
    pub stride: usize,
    pub width: u32,
    pub height: u32,
}

struct Image {
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: vk::ImageView,
}

pub struct Converter {
    vk: VkContext,
    layout: CanvasLayout,
    planes: [Image; 3],
    rgba: Image,
    staging: vk::Buffer,
    staging_memory: vk::DeviceMemory,
    staging_ptr: *mut u8,
    sampler: vk::Sampler,
    set_layout: vk::DescriptorSetLayout,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
    pipeline_layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
    cmd_pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    /// Tiles copied into staging since the last submit.
    dirty: Vec<bool>,
    /// Images were never written: their layout is UNDEFINED.
    fresh: bool,
    /// Target images seen so far (a swapchain's images), with their stale tiles.
    targets: Vec<Target>,
    /// Byte order of the last conversion (a change converts every tile again).
    last_bgr: Option<bool>,
    /// Convert and copy only changed tiles (default). False: the whole canvas every time (to compare, or if a
    /// runtime does not keep swapchain image contents; unverified that every runtime does).
    pub partial: bool,
    /// Two timestamps around each submit (None if the queue has no timestamps).
    queries: Option<vk::QueryPool>,
    /// Nanoseconds per timestamp tick.
    tick_ns: f32,
    /// A submit with timestamps is in flight or finished and not read yet.
    query_pending: bool,
    last_gpu_ms: Option<f32>,
}

// The raw staging pointer is only used from the thread that owns the Converter.
unsafe impl Send for Converter {}

impl Converter {
    pub fn new(vk: &VkContext, layout: CanvasLayout) -> Result<Self> {
        if CanvasLayout::new(layout.columns()) != Some(layout) {
            bail!("bad canvas layout {layout:?}");
        }
        let d = &vk.device;
        unsafe {
            let plane = |format| make_image(vk, layout.canvas_width(), layout.plane_height(), format,
                vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST);
            let planes = [plane(vk::Format::R8_UNORM)?, plane(vk::Format::R8_UNORM)?, plane(vk::Format::R8_UNORM)?];
            let rgba = make_image(vk, layout.canvas_width(), layout.height(), vk::Format::R8G8B8A8_UNORM,
                vk::ImageUsageFlags::STORAGE | vk::ImageUsageFlags::TRANSFER_SRC)?;

            let size = (3 * layout.plane_bytes()) as u64;
            let staging = d.create_buffer(&vk::BufferCreateInfo::default().size(size)
                .usage(vk::BufferUsageFlags::TRANSFER_SRC).sharing_mode(vk::SharingMode::EXCLUSIVE), None)?;
            let req = d.get_buffer_memory_requirements(staging);
            let staging_memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size)
                .memory_type_index(vk.memory_type(req.memory_type_bits,
                    vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)?), None)?;
            d.bind_buffer_memory(staging, staging_memory, 0)?;
            let staging_ptr = d.map_memory(staging_memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())? as *mut u8;
            // Black: Y = 0, Cb = Cr = 128 (the canvas shows black until each tile's first picture).
            let pb = layout.plane_bytes();
            std::ptr::write_bytes(staging_ptr, 0, pb);
            std::ptr::write_bytes(staging_ptr.add(pb), 128, 2 * pb);

            let sampler = d.create_sampler(&vk::SamplerCreateInfo::default()
                .mag_filter(vk::Filter::NEAREST).min_filter(vk::Filter::NEAREST)
                .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
                .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE), None)?;
            let binding = |b, ty| vk::DescriptorSetLayoutBinding::default().binding(b).descriptor_type(ty)
                .descriptor_count(1).stage_flags(vk::ShaderStageFlags::COMPUTE);
            let set_layout = d.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&[
                binding(0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER),
                binding(1, vk::DescriptorType::COMBINED_IMAGE_SAMPLER),
                binding(2, vk::DescriptorType::COMBINED_IMAGE_SAMPLER),
                binding(3, vk::DescriptorType::STORAGE_IMAGE),
            ]), None)?;
            let pool = d.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&[
                vk::DescriptorPoolSize { ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER, descriptor_count: 3 },
                vk::DescriptorPoolSize { ty: vk::DescriptorType::STORAGE_IMAGE, descriptor_count: 1 },
            ]), None)?;
            let set = d.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool)
                .set_layouts(&[set_layout]))?[0];
            let sampled: Vec<[vk::DescriptorImageInfo; 1]> = planes.iter().map(|p| [vk::DescriptorImageInfo {
                sampler, image_view: p.view, image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL }]).collect();
            let storage = [vk::DescriptorImageInfo {
                sampler: vk::Sampler::null(), image_view: rgba.view, image_layout: vk::ImageLayout::GENERAL }];
            let mut writes: Vec<vk::WriteDescriptorSet> = sampled.iter().enumerate().map(|(i, info)|
                vk::WriteDescriptorSet::default().dst_set(set).dst_binding(i as u32)
                    .descriptor_type(vk::DescriptorType::COMBINED_IMAGE_SAMPLER).image_info(info)).collect();
            writes.push(vk::WriteDescriptorSet::default().dst_set(set).dst_binding(3)
                .descriptor_type(vk::DescriptorType::STORAGE_IMAGE).image_info(&storage));
            d.update_descriptor_sets(&writes, &[]);

            let pipeline_layout = d.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default()
                .set_layouts(&[set_layout])
                .push_constant_ranges(&[vk::PushConstantRange {
                    stage_flags: vk::ShaderStageFlags::COMPUTE, offset: 0, size: 20 }]), None)?;
            let code = ash::util::read_spv(&mut Cursor::new(SHADER))?;
            let module = d.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&code), None)?;
            let pipeline = d.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default()
                .stage(vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE)
                    .module(module).name(c"main"))
                .layout(pipeline_layout)], None)
                .map_err(|(_, e)| e)?[0];
            d.destroy_shader_module(module, None);

            let cmd_pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default()
                .queue_family_index(vk.queue_family_index)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)?;
            let cmd = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(cmd_pool)
                .command_buffer_count(1))?[0];
            let fence = d.create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None)?;
            let qf = vk.instance.get_physical_device_queue_family_properties(vk.physical_device)
                [vk.queue_family_index as usize];
            let limits = vk.instance.get_physical_device_properties(vk.physical_device).limits;
            let queries = if qf.timestamp_valid_bits > 0 && limits.timestamp_period > 0.0 {
                Some(d.create_query_pool(&vk::QueryPoolCreateInfo::default().query_type(vk::QueryType::TIMESTAMP)
                    .query_count(2), None)?)
            } else {
                None
            };

            Ok(Self {
                vk: vk.clone(), layout, planes, rgba, staging, staging_memory, staging_ptr, sampler, set_layout, pool,
                set, pipeline_layout, pipeline, cmd_pool, cmd, fence, dirty: vec![true; layout.tiles() as usize],
                fresh: true, targets: Vec::new(), last_bgr: None, partial: true, queries, tick_ns: limits.timestamp_period, query_pending: false, last_gpu_ms: None,
            })
        }
    }

    pub fn layout(&self) -> CanvasLayout {
        self.layout
    }

    /// Waits until the previous update finished on the GPU, so the staging buffer can be written again.
    pub fn wait_idle(&self) -> Result<()> {
        unsafe { self.vk.device.wait_for_fences(&[self.fence], true, u64::MAX)? };
        Ok(())
    }

    /// GPU time of the last finished update (upload + convert + copy), in milliseconds. Call after `wait_idle`.
    pub fn take_gpu_ms(&mut self) -> Option<f32> {
        if let (Some(pool), true) = (self.queries, self.query_pending) {
            let mut ts = [0u64; 2];
            let ok = unsafe { self.vk.device.get_query_pool_results(pool, 0, &mut ts, vk::QueryResultFlags::TYPE_64) };
            self.query_pending = false;
            if ok.is_ok() && ts[1] >= ts[0] {
                self.last_gpu_ms = Some((ts[1] - ts[0]) as f32 * self.tick_ns / 1e6);
                return self.last_gpu_ms;
            }
        }
        None
    }

    /// Copies one tile's three planes into the staging buffer. Call `wait_idle` first.
    pub fn put_tile(&mut self, tile: u32, planes: [PlaneData<'_>; 3]) -> Result<()> {
        let l = self.layout;
        let Some((_, _, tw, th)) = l.tile_place(tile) else {
            bail!("tile {tile} out of range ({} tiles)", l.tiles());
        };
        for (p, plane) in planes.iter().enumerate() {
            if plane.width != tw || plane.height != th {
                bail!("tile {tile} plane {p} is {}x{}, expected {tw}x{th}", plane.width, plane.height);
            }
            let w = tw as usize;
            let base = p * l.plane_bytes() + tile as usize * l.slot_bytes();
            for row in 0..plane.height as usize {
                let src = &plane.data[row * plane.stride..row * plane.stride + w];
                unsafe { std::ptr::copy_nonoverlapping(src.as_ptr(), self.staging_ptr.add(base + row * w), w) };
            }
        }
        self.dirty[tile as usize] = true;
        Ok(())
    }

    /// Forgets the target images (call when the swapchain is made again: its images are new).
    pub fn forget_targets(&mut self) {
        self.targets.clear();
    }

    /// Records and submits: upload dirty tiles, convert them, copy the tiles `target` does not have into it (an
    /// image of at least the canvas size, usage TRANSFER_DST). `target` ends in COLOR_ATTACHMENT_OPTIMAL. `bgr`:
    /// the target is B8G8R8A8.
    pub fn submit(&mut self, target: vk::Image, bgr: bool) -> Result<()> {
        let l = self.layout;
        let dest = Dest { image: target, rect: (0, 0, l.canvas_width(), l.height()) };
        self.submit_to(&[dest], bgr, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL).map(|_| ())
    }

    /// Like `submit`, but one image per canvas column (Mac display): `targets[i]` holds column `i` (its own width
    /// and visible height). The images end in `final_layout`; the layout change is part of the same submit, so
    /// the CPU does not wait for the GPU. Returns, per column, whether its image changed.
    pub fn submit_columns(&mut self, targets: &[vk::Image], final_layout: vk::ImageLayout) -> Result<Vec<bool>> {
        let l = self.layout;
        if targets.len() != l.columns().len() {
            bail!("{} target images for {} canvas columns", targets.len(), l.columns().len());
        }
        let dests: Vec<Dest> = targets.iter().enumerate()
            .filter_map(|(i, &image)| l.column_rect(i).map(|rect| Dest { image, rect }))
            .collect();
        self.submit_to(&dests, false, final_layout)
    }

    fn submit_to(&mut self, dests: &[Dest], bgr: bool, final_layout: vk::ImageLayout) -> Result<Vec<bool>> {
        let l = self.layout;
        let all = self.fresh || !self.partial || self.last_bgr != Some(bgr);
        let convert: Vec<u32> = (0..l.tiles()).filter(|&t| all || self.dirty[t as usize]).collect();
        self.last_bgr = Some(bgr);
        for tg in &mut self.targets {
            for &t in &convert {
                tg.stale[t as usize] = true;
            }
        }
        // Per destination: its old layout and the canvas rectangles to copy into it (already in image coordinates).
        let mut jobs: Vec<(vk::Image, vk::ImageLayout, Vec<(u32, u32, u32, u32, u32, u32)>)> = Vec::new();
        for dest in dests {
            let (x0, y0, w0, h0) = dest.rect;
            let inside = |t: u32| l.tile_rect(t).is_some_and(|(x, y, _, _)| x >= x0 && x < x0 + w0 && y >= y0 && y < y0 + h0);
            let ti = match self.targets.iter().position(|tg| tg.image == dest.image) {
                Some(i) => i,
                None => {
                    if self.targets.len() >= 8 {
                        self.targets.clear(); // old swapchain images
                    }
                    self.targets.push(Target { image: dest.image, stale: vec![true; l.tiles() as usize], written: false,
                        layout: vk::ImageLayout::UNDEFINED });
                    self.targets.len() - 1
                }
            };
            let tg = &mut self.targets[ti];
            let copy: Vec<u32> = (0..l.tiles())
                .filter(|&t| inside(t) && (!self.partial || !tg.written || tg.stale[t as usize])).collect();
            let old = if tg.written && self.partial { tg.layout } else { vk::ImageLayout::UNDEFINED };
            tg.stale.iter_mut().for_each(|s| *s = false);
            if copy.is_empty() && tg.written {
                jobs.push((dest.image, old, Vec::new())); // nothing new: it keeps its layout
                continue;
            }
            tg.written = true;
            tg.layout = final_layout;
            let rects = rects_of(&l, &copy).into_iter().map(|(x, y, w, h)| (x, y, x - x0, y - y0, w, h)).collect();
            jobs.push((dest.image, old, rects));
        }
        let changed: Vec<bool> = jobs.iter().map(|j| !j.2.is_empty()).collect();
        let d = &self.vk.device;
        let color = vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0, level_count: 1, base_array_layer: 0,
            layer_count: 1 };
        let layers = vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0, base_array_layer: 0, layer_count: 1 };
        let barrier = |image, old, new, src: vk::AccessFlags, dst: vk::AccessFlags| vk::ImageMemoryBarrier::default()
            .image(image).old_layout(old).new_layout(new).src_access_mask(src).dst_access_mask(dst)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .subresource_range(color);
        let final_access = match final_layout {
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL => vk::AccessFlags::TRANSFER_READ,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL => vk::AccessFlags::SHADER_READ,
            _ => vk::AccessFlags::COLOR_ATTACHMENT_READ | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
        };
        unsafe {
            d.reset_fences(&[self.fence])?;
            d.reset_command_buffer(self.cmd, vk::CommandBufferResetFlags::empty())?;
            d.begin_command_buffer(self.cmd, &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            if let Some(pool) = self.queries {
                d.cmd_reset_query_pool(self.cmd, pool, 0, 2);
                d.cmd_write_timestamp(self.cmd, vk::PipelineStageFlags::TOP_OF_PIPE, pool, 0);
            }

            // 1. Staging -> plane images, for the dirty tiles only.
            let plane_old = if self.fresh { vk::ImageLayout::UNDEFINED } else { vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL };
            let to_dst: Vec<_> = self.planes.iter().map(|p| barrier(p.image, plane_old,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::AccessFlags::SHADER_READ, vk::AccessFlags::TRANSFER_WRITE)).collect();
            d.cmd_pipeline_barrier(self.cmd, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(), &[], &[], &to_dst);
            for (p, plane) in self.planes.iter().enumerate() {
                let regions: Vec<vk::BufferImageCopy> = (0..l.tiles()).filter(|&t| self.dirty[t as usize] || self.fresh)
                    .filter_map(|t| l.tile_place(t).map(|place| (t, place)))
                    .map(|(t, (x, y, w, h))| vk::BufferImageCopy {
                        buffer_offset: (p * l.plane_bytes() + t as usize * l.slot_bytes()) as u64,
                        buffer_row_length: 0,
                        buffer_image_height: 0,
                        image_subresource: layers,
                        image_offset: vk::Offset3D { x: x as i32, y: y as i32, z: 0 },
                        image_extent: vk::Extent3D { width: w, height: h, depth: 1 },
                    }).collect();
                if !regions.is_empty() {
                    d.cmd_copy_buffer_to_image(self.cmd, self.staging, plane.image,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL, &regions);
                }
            }
            let to_read: Vec<_> = self.planes.iter().map(|p| barrier(p.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ)).collect();
            let rgba_old = if self.fresh { vk::ImageLayout::UNDEFINED } else { vk::ImageLayout::TRANSFER_SRC_OPTIMAL };
            let mut pre_compute = to_read;
            pre_compute.push(barrier(self.rgba.image, rgba_old, vk::ImageLayout::GENERAL,
                vk::AccessFlags::TRANSFER_READ, vk::AccessFlags::SHADER_WRITE));
            d.cmd_pipeline_barrier(self.cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COMPUTE_SHADER,
                vk::DependencyFlags::empty(), &[], &[], &pre_compute);

            // 2. Convert the changed tiles (all of them: one dispatch for the canvas).
            d.cmd_bind_pipeline(self.cmd, vk::PipelineBindPoint::COMPUTE, self.pipeline);
            d.cmd_bind_descriptor_sets(self.cmd, vk::PipelineBindPoint::COMPUTE, self.pipeline_layout, 0, &[self.set], &[]);
            // One rectangle for a whole column whose tiles all changed, else one per tile.
            let rects = rects_of(&l, &convert);
            for (x, y, w, h) in rects {
                let params: [u32; 5] = [x, y, x + w, y + h, bgr as u32];
                let bytes: Vec<u8> = params.iter().flat_map(|v| v.to_ne_bytes()).collect();
                d.cmd_push_constants(self.cmd, self.pipeline_layout, vk::ShaderStageFlags::COMPUTE, 0, &bytes);
                d.cmd_dispatch(self.cmd, w.div_ceil(16), h.div_ceil(16), 1);
            }

            // 3. RGBA -> targets. A target may still be read by earlier work on the queue (the runtime's copy
            // of the last picture): wait for all earlier commands before writing it.
            d.cmd_pipeline_barrier(self.cmd, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::TRANSFER,
                vk::DependencyFlags::empty(), &[], &[], &[
                    barrier(self.rgba.image, vk::ImageLayout::GENERAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::TRANSFER_READ)]);
            let to_write: Vec<_> = jobs.iter().filter(|j| !j.2.is_empty())
                .map(|(image, old, _)| barrier(*image, *old, vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::AccessFlags::MEMORY_READ, vk::AccessFlags::TRANSFER_WRITE)).collect();
            if !to_write.is_empty() {
                d.cmd_pipeline_barrier(self.cmd, vk::PipelineStageFlags::ALL_COMMANDS, vk::PipelineStageFlags::TRANSFER,
                    vk::DependencyFlags::empty(), &[], &[], &to_write);
            }
            for (image, _, rects) in jobs.iter().filter(|j| !j.2.is_empty()) {
                let regions: Vec<vk::ImageCopy> = rects.iter().map(|&(sx, sy, dx, dy, w, h)| vk::ImageCopy {
                    src_subresource: layers, src_offset: vk::Offset3D { x: sx as i32, y: sy as i32, z: 0 },
                    dst_subresource: layers, dst_offset: vk::Offset3D { x: dx as i32, y: dy as i32, z: 0 },
                    extent: vk::Extent3D { width: w, height: h, depth: 1 } }).collect();
                d.cmd_copy_image(self.cmd, self.rgba.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, *image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL, &regions);
            }
            let to_final: Vec<_> = jobs.iter().filter(|j| !j.2.is_empty())
                .map(|(image, _, _)| barrier(*image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, final_layout,
                    vk::AccessFlags::TRANSFER_WRITE, final_access)).collect();
            if !to_final.is_empty() {
                d.cmd_pipeline_barrier(self.cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::ALL_COMMANDS,
                    vk::DependencyFlags::empty(), &[], &[], &to_final);
            }
            if let Some(pool) = self.queries {
                d.cmd_write_timestamp(self.cmd, vk::PipelineStageFlags::BOTTOM_OF_PIPE, pool, 1);
            }
            d.end_command_buffer(self.cmd)?;
            d.queue_submit(self.vk.queue, &[vk::SubmitInfo::default().command_buffers(&[self.cmd])], self.fence)?;
        }
        self.query_pending = self.queries.is_some();
        self.dirty.iter_mut().for_each(|t| *t = false);
        self.fresh = false;
        Ok(changed)
    }
}

/// The canvas rectangles of `tiles` (sorted): a whole column as one rectangle when all its tiles are there.
fn rects_of(l: &CanvasLayout, tiles: &[u32]) -> Vec<(u32, u32, u32, u32)> {
    let mut out = Vec::new();
    let mut first = 0;
    for (i, c) in l.columns().iter().enumerate() {
        let mine: Vec<u32> = tiles.iter().copied().filter(|&t| t >= first && t < first + c.tiles).collect();
        if mine.len() == c.tiles as usize {
            out.extend(l.column_rect(i));
        } else {
            out.extend(mine.iter().filter_map(|&t| l.tile_rect(t)));
        }
        first += c.tiles;
    }
    out
}

impl Converter {
    /// Debug: copies the last converted RGBA image back to the CPU (`width * height * 4` bytes, row by row).
    /// Waits for the GPU. Call after at least one `submit`.
    pub fn read_rgba(&self) -> Result<Vec<u8>> {
        if self.fresh {
            bail!("nothing converted yet");
        }
        let d = &self.vk.device;
        let l = self.layout;
        let size = l.canvas_width() as u64 * l.height() as u64 * 4;
        unsafe {
            self.wait_idle()?;
            let buf = d.create_buffer(&vk::BufferCreateInfo::default().size(size)
                .usage(vk::BufferUsageFlags::TRANSFER_DST).sharing_mode(vk::SharingMode::EXCLUSIVE), None)?;
            let req = d.get_buffer_memory_requirements(buf);
            let mem = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size)
                .memory_type_index(self.vk.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::HOST_VISIBLE
                    | vk::MemoryPropertyFlags::HOST_COHERENT)?), None)?;
            d.bind_buffer_memory(buf, mem, 0)?;
            d.reset_fences(&[self.fence])?;
            d.reset_command_buffer(self.cmd, vk::CommandBufferResetFlags::empty())?;
            d.begin_command_buffer(self.cmd, &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            // After `submit` the RGBA image is in TRANSFER_SRC_OPTIMAL.
            d.cmd_copy_image_to_buffer(self.cmd, self.rgba.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, buf,
                &[vk::BufferImageCopy {
                    buffer_offset: 0, buffer_row_length: 0, buffer_image_height: 0,
                    image_subresource: vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0, base_array_layer: 0, layer_count: 1 },
                    image_offset: vk::Offset3D::default(),
                    image_extent: vk::Extent3D { width: l.canvas_width(), height: l.height(), depth: 1 },
                }]);
            d.end_command_buffer(self.cmd)?;
            d.queue_submit(self.vk.queue, &[vk::SubmitInfo::default().command_buffers(&[self.cmd])], self.fence)?;
            self.wait_idle()?;
            let ptr = d.map_memory(mem, 0, size, vk::MemoryMapFlags::empty())? as *const u8;
            let out = std::slice::from_raw_parts(ptr, size as usize).to_vec();
            d.unmap_memory(mem);
            d.destroy_buffer(buf, None);
            d.free_memory(mem, None);
            Ok(out)
        }
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        let d = &self.vk.device;
        unsafe {
            let _ = d.device_wait_idle();
            d.destroy_fence(self.fence, None);
            if let Some(pool) = self.queries {
                d.destroy_query_pool(pool, None);
            }
            d.destroy_command_pool(self.cmd_pool, None);
            d.destroy_pipeline(self.pipeline, None);
            d.destroy_pipeline_layout(self.pipeline_layout, None);
            d.destroy_descriptor_pool(self.pool, None);
            d.destroy_descriptor_set_layout(self.set_layout, None);
            d.destroy_sampler(self.sampler, None);
            d.unmap_memory(self.staging_memory);
            d.destroy_buffer(self.staging, None);
            d.free_memory(self.staging_memory, None);
            for img in self.planes.iter().chain(std::iter::once(&self.rgba)) {
                d.destroy_image_view(img.view, None);
                d.destroy_image(img.image, None);
                d.free_memory(img.memory, None);
            }
        }
    }
}

/// Copies `rgba` (width * height * 4 bytes) into `target` once and leaves it in COLOR_ATTACHMENT_OPTIMAL.
/// Blocks until done. For small static images (the cursor).
pub fn upload_rgba_once(vk: &VkContext, target: vk::Image, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    if rgba.len() != (width * height * 4) as usize {
        bail!("rgba size {} is not {width}x{height}x4", rgba.len());
    }
    let d = &vk.device;
    unsafe {
        let buf = d.create_buffer(&vk::BufferCreateInfo::default().size(rgba.len() as u64)
            .usage(vk::BufferUsageFlags::TRANSFER_SRC).sharing_mode(vk::SharingMode::EXCLUSIVE), None)?;
        let req = d.get_buffer_memory_requirements(buf);
        let mem = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size)
            .memory_type_index(vk.memory_type(req.memory_type_bits,
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)?), None)?;
        d.bind_buffer_memory(buf, mem, 0)?;
        let ptr = d.map_memory(mem, 0, rgba.len() as u64, vk::MemoryMapFlags::empty())? as *mut u8;
        std::ptr::copy_nonoverlapping(rgba.as_ptr(), ptr, rgba.len());
        d.unmap_memory(mem);
        let pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default()
            .queue_family_index(vk.queue_family_index), None)?;
        let cmd = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(pool)
            .command_buffer_count(1))?[0];
        let range = vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR, base_mip_level: 0,
            level_count: 1, base_array_layer: 0, layer_count: 1 };
        let barrier = |old, new, src, dst| vk::ImageMemoryBarrier::default().image(target).old_layout(old)
            .new_layout(new).src_access_mask(src).dst_access_mask(dst).subresource_range(range)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED).dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
        d.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default()
            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
        d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TOP_OF_PIPE, vk::PipelineStageFlags::TRANSFER,
            vk::DependencyFlags::empty(), &[], &[], &[barrier(vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE)]);
        d.cmd_copy_buffer_to_image(cmd, buf, target, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &[vk::BufferImageCopy {
            buffer_offset: 0, buffer_row_length: 0, buffer_image_height: 0,
            image_subresource: vk::ImageSubresourceLayers { aspect_mask: vk::ImageAspectFlags::COLOR, mip_level: 0,
                base_array_layer: 0, layer_count: 1 },
            image_offset: vk::Offset3D::default(),
            image_extent: vk::Extent3D { width, height, depth: 1 },
        }]);
        d.cmd_pipeline_barrier(cmd, vk::PipelineStageFlags::TRANSFER, vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            vk::DependencyFlags::empty(), &[], &[], &[barrier(vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL, vk::AccessFlags::TRANSFER_WRITE,
                vk::AccessFlags::COLOR_ATTACHMENT_READ)]);
        d.end_command_buffer(cmd)?;
        let fence = d.create_fence(&vk::FenceCreateInfo::default(), None)?;
        d.queue_submit(vk.queue, &[vk::SubmitInfo::default().command_buffers(&[cmd])], fence)?;
        d.wait_for_fences(&[fence], true, u64::MAX)?;
        d.destroy_fence(fence, None);
        d.destroy_command_pool(pool, None);
        d.destroy_buffer(buf, None);
        d.free_memory(mem, None);
    }
    Ok(())
}

/// A round cursor dot: white with a dark ring, transparent outside (straight alpha, sRGB values).
pub fn cursor_dot(size: u32) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let c = (size as f32 - 1.0) / 2.0;
    let r = size as f32 / 2.0;
    for y in 0..size {
        for x in 0..size {
            let d = ((x as f32 - c).powi(2) + (y as f32 - c).powi(2)).sqrt();
            let i = ((y * size + x) * 4) as usize;
            let alpha = (r - d).clamp(0.0, 1.0); // 1 px soft edge
            let shade = if d > r * 0.7 { 40 } else { 255 };
            out[i..i + 4].copy_from_slice(&[shade, shade, shade, (alpha * 255.0) as u8]);
        }
    }
    out
}

unsafe fn make_image(vk: &VkContext, width: u32, height: u32, format: vk::Format, usage: vk::ImageUsageFlags)
    -> Result<Image> {
    let d = &vk.device;
    unsafe {
        let image = d.create_image(&vk::ImageCreateInfo::default().image_type(vk::ImageType::TYPE_2D).format(format)
            .extent(vk::Extent3D { width, height, depth: 1 }).mip_levels(1).array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1).tiling(vk::ImageTiling::OPTIMAL).usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE).initial_layout(vk::ImageLayout::UNDEFINED), None)?;
        let req = d.get_image_memory_requirements(image);
        let memory = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size)
            .memory_type_index(vk.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?), None)?;
        d.bind_image_memory(image, memory, 0)?;
        let view = d.create_image_view(&vk::ImageViewCreateInfo::default().image(image)
            .view_type(vk::ImageViewType::TYPE_2D).format(format)
            .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 }), None)?;
        Ok(Image { image, memory, view })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn col(width: u32, tiles: u32, height: u32) -> Column {
        Column { width, tile_height: 544, tiles, height }
    }

    #[test]
    fn four_columns_number_tiles_column_by_column() {
        let cols = [col(2384, 3, 1456), col(1920, 4, 2160), col(3840, 4, 2160), col(2560, 3, 1440)];
        let l = CanvasLayout::new(&cols).expect("4 columns");
        assert_eq!(l.columns().len(), 4);
        assert_eq!(l.tiles(), 14);
        assert_eq!(l.canvas_width(), 2384 + 1920 + 3840 + 2560);
        assert_eq!(l.height(), 2160);
        assert_eq!(l.column_rect(0), Some((0, 0, 2384, 1456)));
        assert_eq!(l.column_rect(2), Some((4304, 0, 3840, 2160)));
        assert_eq!(l.column_rect(3), Some((8144, 0, 2560, 1440)));
        assert_eq!(l.column_rect(4), None);
        // Tile 3 is the first of column 1; tile 7 the first of column 2; tile 13 the last of column 3.
        assert_eq!(l.tile_place(2), Some((0, 2 * 544, 2384, 544)));
        assert_eq!(l.tile_place(3), Some((2384, 0, 1920, 544)));
        assert_eq!(l.tile_place(7), Some((4304, 0, 3840, 544)));
        assert_eq!(l.tile_place(13), Some((8144, 2 * 544, 2560, 544)));
        assert_eq!(l.tile_place(14), None);
        // The last tile of column 3 is cut at the visible height (1440 - 1088 = 352 rows).
        assert_eq!(l.tile_rect(13), Some((8144, 1088, 2560, 352)));
        assert_eq!(rects_of(&l, &[0, 1, 2]), vec![(0, 0, 2384, 1456)]);
        assert_eq!(rects_of(&l, &[3, 13]), vec![(2384, 0, 1920, 544), (8144, 1088, 2560, 352)]);
    }

    #[test]
    fn five_columns_are_refused() {
        assert!(CanvasLayout::new(&[col(100, 1, 100); 5]).is_none());
        assert!(CanvasLayout::new(&[col(100, 1, 100); 4]).is_some());
        assert_eq!(CanvasLayout::uniform(100, 544, 8, 544, 9).columns().len(), MAX_COLUMNS);
    }
}
