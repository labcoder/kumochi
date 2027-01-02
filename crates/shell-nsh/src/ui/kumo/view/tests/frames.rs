use std::sync::Arc;
use std::time::Instant;

use kumochi_shell_core::presence::geometry::Position;
use nsh_core::animation::AnimationValue;
use nsh_core::shader::ShaderLayer;
use nsh_core::{Points, Size};
use nsh_engine::shader::{PixelFormat, Renderer, ShaderView};

use super::super::*;
use crate::ui::kumo::tests::{open, place};

fn same_picture(a: &[u8], b: &[u8]) {
    assert_eq!(a.len(), b.len(), "the handoff resized the picture");
    let difference = a.iter().zip(b).map(|(x, y)| x.abs_diff(*y)).max();
    assert!(
        difference.is_some_and(|d| d <= 2),
        "largest channel change: {difference:?}"
    );
}

fn pictures() -> impl Fn(Words, f32) -> Vec<u8> {
    let renderer = Renderer::new(PixelFormat::Rgba).expect("Direct3D including WARP");
    let shader = Shader::compile(&shader_source()).expect("the cloud compiles");
    let dock = place(open(Position::TopCenter, 1.0), Some(64.0), 1.0, 0.0).expect("peek");
    let [_, _, w, h] = dock.frame;
    move |pose: Words, delta: f32| {
        let mut values: Vec<_> = pose
            .form
            .packed(pose, dock.header, true)
            .into_iter()
            .chain(dock.packed(pose))
            .chain([pose.form.movement()])
            .map(UniformValue::from)
            .chain(SKYLIGHT.colors(true))
            .chain([UniformValue::from([0.0; 4])])
            .collect();
        let UniformValue::List(k) = &mut values[8] else {
            panic!("placement")
        };
        k[3] = UniformValue::Animated(1);
        let mut warnings = Vec::new();
        let layer = ShaderLayer::new(
            shader.clone(),
            &[("w".into(), values.into())],
            &mut warnings,
        );
        assert!(warnings.is_empty(), "{warnings:?}");
        let mut view = ShaderView::default();
        view.set_size(Size::new(Points(w), Points(h)), 1.0);
        view.set_layer(Some(Arc::new(layer)));
        view.set_slot(0, AnimationValue::Number(delta));
        let at = Instant::now();
        while !view.render(&renderer, at) {
            assert!(at.elapsed() < Duration::from_secs(5), "no picture");
            std::thread::sleep(Duration::from_millis(1));
        }
        let frame = view.frame();
        let width = usize::try_from(frame.width).expect("small width");
        let rgba = frame.tight();
        let pixels = rgba.as_chunks::<4>().0;
        assert!(pixels.iter().any(|p| p[3] > 200), "no body");
        assert!(
            pixels[..pixels.len() / 5].iter().any(|p| p[3] > 0),
            "no smoke above the crown"
        );
        for (index, pixel) in pixels.iter().enumerate().filter(|(_, p)| p[3] > 0) {
            let x = index % width;
            assert!(
                x > 0 && x + 1 < width && index >= width && index + width < rgba.len() / 4,
                "clipped body or smoke: {pixel:?}"
            );
        }
        rgba.into_owned()
    }
}

#[test]
fn the_native_and_paced_pictures_meet_at_entry_wrap_and_a_late_handback() {
    let picture = pictures();
    let input = |run| Input {
        smoke: Smoke::Flow,
        ..Input::new(
            None,
            Told::only(Facts {
                run,
                ..Facts::READY
            }),
            false,
            true,
        )
    };
    let start = Instant::now();
    for (run, ms) in [(Run::Thinking, 3840), (Run::Working, 1000)] {
        let mut stage = Stage::new(Facts::READY, start, VoiceLevel::default());
        let ready = stage.step(input(Run::None), start);
        let first = stage.dock_step(input(run), start, false);
        same_picture(&picture(ready.words, 0.0), &picture(first.words, 0.0));
        let launch = start + Duration::from_millis(ms);
        let hand = stage.dock_step(input(run), launch, false);
        assert_eq!(hand.wake, Wake::None);
        let initial = picture(hand.words, 0.0);
        same_picture(&initial, &picture(hand.words, 2100.0));
        let moving = picture(hand.words, 0.25);
        assert_ne!(moving, initial);
        let late = launch + Duration::from_millis(650);
        stage.reclaim(late, Some(0.25));
        let exit = stage.dock_step(input(Run::Done(late)), late, false);
        same_picture(&moving, &picture(exit.words, 0.0));

        let full = input(run);
        let mut stage = Stage::new(full.told.facts, start, VoiceLevel::default());
        stage.step(full, start);
        let hid = start + Duration::from_millis(5300);
        let seen = hid + Duration::from_secs(3);
        let before = stage.step(full, hid);
        let still = stage.step(
            Input {
                motion: Motion::Reduced,
                ..full
            },
            hid,
        );
        let back = stage.step(full, seen);
        let later = stage.step(full, seen + Duration::from_millis(250));
        let rest = picture(still.words, 0.0);
        let body = rest.len() / 2..;
        assert!(picture(before.words, 0.0)[body.clone()] != rest[body.clone()]);
        same_picture(&rest, &picture(back.words, 0.0));
        assert!(picture(later.words, 0.0)[body.clone()] != rest[body]);
    }
    let work = input(Run::Working);
    let mut stage = Stage::new(work.told.facts, start, VoiceLevel::default());
    let initial = stage.step(work, start);
    let interrupt = start + Duration::from_millis(373);
    let cut = stage.step(input(Run::Thinking), interrupt);
    let alpha = |data: Vec<u8>| data.into_iter().skip(3).step_by(4).collect::<Vec<_>>();
    same_picture(
        &alpha(picture(initial.words, 0.373)),
        &alpha(picture(cut.words, 0.0)),
    );
}
