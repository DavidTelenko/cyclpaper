//! Frame throughput benchmark. Target: well above 1000 fps (frame time < 1 ms) at 1080p.

use criterion::{Criterion, Throughput, criterion_group, criterion_main};
use cycl_core::render::{PixelFormat, Renderer};
use cycl_core::{Animator, BlendMode, Cycle, CycleMode, IndexedImage};
use std::hint::black_box;

fn scene(width: u32, height: u32) -> (IndexedImage, Vec<Cycle>) {
    let palette = (0..=255u8).map(|i| [i, 255 - i, i / 2, 255]).collect();
    let pixels = (0..width * height)
        .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
        .collect();
    let cycle = |name: &str, start, end, rate_hz, mode| Cycle {
        name: Some(name.into()),
        start,
        end,
        rate_hz,
        mode,
    };
    let cycles = vec![
        cycle("a", 16, 31, 12.0, CycleMode::Forward),
        cycle("b", 32, 47, 4.5, CycleMode::Pingpong),
        cycle("c", 48, 63, 8.0, CycleMode::Reverse),
        cycle("d", 64, 71, 1.2, CycleMode::Pingpong),
    ];
    (
        IndexedImage::new(width, height, palette, pixels).expect("image"),
        cycles,
    )
}

fn frame(c: &mut Criterion) {
    let mut group = c.benchmark_group("frame");
    for (w, h) in [(640, 480), (1920, 1080)] {
        let (image, cycles) = scene(w, h);
        group.throughput(Throughput::Elements(1));
        for blend in [BlendMode::Standard, BlendMode::Blend] {
            let mut animator = Animator::new(&image.palette, &cycles, blend);
            let mut renderer = Renderer::new(&image, &animator, PixelFormat::Rgba8);
            group.bench_function(format!("{w}x{h}/{blend:?}"), |b| {
                b.iter(|| {
                    animator.advance(1.0 / 60.0);
                    black_box(renderer.render(&animator));
                })
            });
        }
    }
    group.finish();
}

criterion_group!(benches, frame);
criterion_main!(benches);
