// SPDX-License-Identifier: AGPL-3.0-or-later
//! Measures the CPU copy of decoded planes into a mapped staging buffer, per Vulkan memory type (uncached
//! write-combined vs cached coherent). Run on the Frame:
//! `cargo test --release -p screenpane-render --test copy_bench -- --ignored --nocapture`.

use std::time::Instant;

use ash::vk;
use screenpane_render::headless::Headless;

/// One 4K tile of Apple's stream: 3840x544, three planes of one byte per sample.
const W: usize = 3840;
const H: usize = 544;
const TILES: usize = 8;

#[test]
#[ignore = "benchmark: run on the Frame"]
fn plane_copy_per_memory_type() {
    let gpu = Headless::new().expect("Vulkan device");
    let vk = &gpu.vk;
    let d = &vk.device;
    let props = unsafe { vk.instance.get_physical_device_memory_properties(vk.physical_device) };
    let size = TILES * 3 * W * H;
    // Decoder output: a stride a bit larger than the width, like libavcodec's (64-byte aligned rows + padding).
    let stride = W + 64;
    let src: Vec<u8> = (0..stride * H).map(|i| i as u8).collect();
    for want in [vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT | vk::MemoryPropertyFlags::HOST_CACHED]
    {
        unsafe {
            let buf = d.create_buffer(&vk::BufferCreateInfo::default().size(size as u64)
                .usage(vk::BufferUsageFlags::TRANSFER_SRC).sharing_mode(vk::SharingMode::EXCLUSIVE), None).unwrap();
            let req = d.get_buffer_memory_requirements(buf);
            let Some(ty) = (0..props.memory_type_count).find(|&i| req.memory_type_bits & (1 << i) != 0
                && props.memory_types[i as usize].property_flags.contains(want))
            else {
                eprintln!("{want:?}: no memory type");
                continue;
            };
            let mem = d.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(req.size)
                .memory_type_index(ty), None).unwrap();
            d.bind_buffer_memory(buf, mem, 0).unwrap();
            let dst = d.map_memory(mem, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()).unwrap() as *mut u8;
            let mut ms = Vec::new();
            for _ in 0..20 {
                let t = Instant::now();
                for plane in 0..TILES * 3 {
                    let base = plane * W * H;
                    for row in 0..H {
                        std::ptr::copy_nonoverlapping(src.as_ptr().add(row * stride), dst.add(base + row * W), W);
                    }
                }
                ms.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            ms.sort_by(f64::total_cmp);
            let mb = size as f64 / 1e6;
            eprintln!("type {ty} {:?}: {TILES} tiles ({mb:.0} MB) p50 {:.2} ms, min {:.2} ms ({:.1} GB/s)",
                props.memory_types[ty as usize].property_flags, ms[10], ms[0], mb / ms[10]);
            d.unmap_memory(mem);
            d.destroy_buffer(buf, None);
            d.free_memory(mem, None);
        }
    }
}
