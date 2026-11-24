// SPDX-License-Identifier: AGPL-3.0-or-later
//! Draws egui output (the menu, `screenpane-ui`) into images we are given (the menu's swapchain images), with
//! egui-ash-renderer (MIT) and a render pass. The image is cleared to transparent first; egui's colours are
//! premultiplied alpha. Each draw ends with the image in COLOR_ATTACHMENT_OPTIMAL, as OpenXR expects.

use anyhow::{Context, Result};
use ash::vk;
use egui_ash_renderer::allocator::DefaultAllocator;
use egui_ash_renderer::{Options, RenderMode, Renderer};

use crate::VkContext;

pub struct MenuRenderer {
    vk: VkContext,
    renderer: Option<Renderer<DefaultAllocator>>,
    render_pass: vk::RenderPass,
    /// One per target image.
    targets: Vec<(vk::ImageView, vk::Framebuffer)>,
    extent: vk::Extent2D,
    cmd_pool: vk::CommandPool,
    cmd: vk::CommandBuffer,
    fence: vk::Fence,
    /// Textures egui freed, to drop after the next draw finished.
    to_free: Vec<egui::TextureId>,
}

// The renderer holds Vulkan handles only; it is used from the thread that owns it.
unsafe impl Send for MenuRenderer {}

impl MenuRenderer {
    /// `images`: the target images (usage COLOR_ATTACHMENT), all `width` x `height` in `format`. `srgb`: the format
    /// is an sRGB one (the GPU encodes the output).
    pub fn new(vk: &VkContext, format: vk::Format, srgb: bool, (width, height): (u32, u32), images: &[vk::Image])
        -> Result<Self> {
        let d = &vk.device;
        unsafe {
            let attachment = vk::AttachmentDescription::default().format(format).samples(vk::SampleCountFlags::TYPE_1)
                .load_op(vk::AttachmentLoadOp::CLEAR).store_op(vk::AttachmentStoreOp::STORE)
                .stencil_load_op(vk::AttachmentLoadOp::DONT_CARE).stencil_store_op(vk::AttachmentStoreOp::DONT_CARE)
                .initial_layout(vk::ImageLayout::UNDEFINED).final_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
            let color = [vk::AttachmentReference { attachment: 0, layout: vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL }];
            let subpass = vk::SubpassDescription::default().pipeline_bind_point(vk::PipelineBindPoint::GRAPHICS)
                .color_attachments(&color);
            let dependency = vk::SubpassDependency::default().src_subpass(vk::SUBPASS_EXTERNAL).dst_subpass(0)
                .src_stage_mask(vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT)
                .dst_stage_mask(vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT)
                .dst_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE);
            let render_pass = d.create_render_pass(&vk::RenderPassCreateInfo::default()
                .attachments(std::slice::from_ref(&attachment)).subpasses(std::slice::from_ref(&subpass))
                .dependencies(std::slice::from_ref(&dependency)), None)?;
            let extent = vk::Extent2D { width, height };
            let mut targets = Vec::new();
            for &image in images {
                let view = d.create_image_view(&vk::ImageViewCreateInfo::default().image(image)
                    .view_type(vk::ImageViewType::TYPE_2D).format(format)
                    .subresource_range(vk::ImageSubresourceRange { aspect_mask: vk::ImageAspectFlags::COLOR,
                        base_mip_level: 0, level_count: 1, base_array_layer: 0, layer_count: 1 }), None)?;
                let fb = d.create_framebuffer(&vk::FramebufferCreateInfo::default().render_pass(render_pass)
                    .attachments(&[view]).width(width).height(height).layers(1), None)?;
                targets.push((view, fb));
            }
            let cmd_pool = d.create_command_pool(&vk::CommandPoolCreateInfo::default()
                .queue_family_index(vk.queue_family_index)
                .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)?;
            let cmd = d.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(cmd_pool)
                .command_buffer_count(1))?[0];
            let fence = d.create_fence(&vk::FenceCreateInfo::default().flags(vk::FenceCreateFlags::SIGNALED), None)?;
            let renderer = Renderer::with_default_allocator(&vk.instance, vk.physical_device, vk.device.clone(),
                RenderMode::RenderPass(render_pass),
                Options { in_flight_frames: 1, srgb_framebuffer: srgb, ..Default::default() })
                .context("creating the egui renderer")?;
            Ok(Self { vk: vk.clone(), renderer: Some(renderer), render_pass, targets, extent, cmd_pool, cmd, fence,
                to_free: Vec::new() })
        }
    }

    /// Draws one egui frame into target image `index`. Applies and then clears `textures_delta`. Waits for the
    /// previous draw first; submits without waiting for this one.
    pub fn draw(&mut self, index: usize, primitives: &[egui::ClippedPrimitive], textures_delta: &mut egui::TexturesDelta,
        pixels_per_point: f32) -> Result<()> {
        let d = &self.vk.device;
        let renderer = self.renderer.as_mut().context("menu renderer is gone")?;
        let (_, fb) = *self.targets.get(index).context("no such menu image")?;
        unsafe {
            d.wait_for_fences(&[self.fence], true, u64::MAX)?;
            for id in std::mem::take(&mut self.to_free) {
                renderer.free_texture(id)?;
            }
            // egui 0.36 groups the changes by texture.
            for (id, deltas) in textures_delta.set.iter() {
                for delta in deltas {
                    renderer.set_texture(self.vk.queue, self.cmd_pool, *id, delta)?;
                }
            }
            self.to_free.extend(textures_delta.free.iter().copied());
            textures_delta.clear();

            d.reset_fences(&[self.fence])?;
            d.reset_command_buffer(self.cmd, vk::CommandBufferResetFlags::empty())?;
            d.begin_command_buffer(self.cmd, &vk::CommandBufferBeginInfo::default()
                .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT))?;
            let clear = [vk::ClearValue { color: vk::ClearColorValue { float32: [0.0, 0.0, 0.0, 0.0] } }];
            d.cmd_begin_render_pass(self.cmd, &vk::RenderPassBeginInfo::default().render_pass(self.render_pass)
                .framebuffer(fb).render_area(vk::Rect2D { offset: vk::Offset2D::default(), extent: self.extent })
                .clear_values(&clear), vk::SubpassContents::INLINE);
            renderer.cmd_draw(self.cmd, self.extent, pixels_per_point, primitives)?;
            d.cmd_end_render_pass(self.cmd);
            d.end_command_buffer(self.cmd)?;
            d.queue_submit(self.vk.queue, &[vk::SubmitInfo::default().command_buffers(&[self.cmd])], self.fence)?;
        }
        Ok(())
    }

    /// Waits until the last draw finished.
    pub fn wait_idle(&self) -> Result<()> {
        unsafe { self.vk.device.wait_for_fences(&[self.fence], true, u64::MAX)? };
        Ok(())
    }
}

impl Drop for MenuRenderer {
    fn drop(&mut self) {
        let d = &self.vk.device;
        unsafe {
            let _ = d.device_wait_idle();
            self.renderer = None;
            d.destroy_fence(self.fence, None);
            d.destroy_command_pool(self.cmd_pool, None);
            for (view, fb) in self.targets.drain(..) {
                d.destroy_framebuffer(fb, None);
                d.destroy_image_view(view, None);
            }
            d.destroy_render_pass(self.render_pass, None);
        }
    }
}
