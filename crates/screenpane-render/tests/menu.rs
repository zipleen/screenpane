// SPDX-License-Identifier: AGPL-3.0-or-later
//! The menu draws on the GPU: egui output from `screenpane-ui`, drawn by `MenuRenderer` into an image, read back.
//! Skips without a Vulkan device unless `SCREENPANE_REQUIRE_GPU=1`.

use screenpane_render::headless::Headless;
use screenpane_render::menu::MenuRenderer;
use screenpane_ui::{Menu, MenuState};

#[test]
fn menu_draws_on_the_gpu() {
    let gpu = match Headless::new() {
        Ok(g) => g,
        Err(e) if std::env::var("SCREENPANE_REQUIRE_GPU").as_deref() != Ok("1") => {
            eprintln!("SKIPPED: no Vulkan device ({e:#}); set SCREENPANE_REQUIRE_GPU=1 to fail instead");
            return;
        }
        Err(e) => panic!("no Vulkan device: {e:#}"),
    };
    let (w, h) = (1200, 960);
    let target = gpu.target(w, h).expect("target image");
    let mut r = MenuRenderer::new(&gpu.vk, ash::vk::Format::R8G8B8A8_UNORM, false, (w, h), &[target.image()])
        .expect("menu renderer");
    let mut menu = Menu::new((w, h), 1.5);
    let state = MenuState { status: "test".into(), passthrough: true, curtain: Some(true), dual: false,
        dynamic_resolution: false, width_m: 1.8, distance_m: 1.5, height_m: 0.0, side_angle_deg: None,
        arc_angle_deg: 62.5, cursor_scale: 2.0,
        scroll_speed: 1.0, scroll_reverse: false, stats_panel: false, debug_log: false, full_canvas_copy: false, smear_after_loss: false, mac_state: None, layouts: vec!["US"], layout: Some(0), connect: None, mic: Default::default(),
        macs: Vec::new(), can_add_mac: false, mac_keyboard: false, typing_to: None };
    // Two frames: the first one uploads the font texture.
    for _ in 0..2 {
        let (_, mut f) = menu.frame(&state, None, false, 0.016);
        r.draw(0, &f.primitives, &mut f.textures_delta, f.pixels_per_point).expect("draw");
    }
    r.wait_idle().unwrap();
    let px = target.read(w, h).expect("read back");
    let opaque = px.as_chunks::<4>().0.iter().filter(|p| p[3] > 200).count();
    let bright = px.as_chunks::<4>().0.iter().filter(|p| p[0] > 150 && p[1] > 150 && p[2] > 150).count();
    let total = (w * h) as usize;
    assert!(opaque > total / 3, "the panel is drawn: {opaque} of {total} pixels opaque");
    assert!(bright > 1000, "there is text: {bright} bright pixels");
    drop(r);
    drop(target);
}
