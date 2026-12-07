//! The test signal runs on the audio thread, so rendering, switching sources
//! and swapping clips must never allocate or free. `assert_no_alloc` is the
//! checker nih-plug installs for `assert_process_allocs`: in debug builds any
//! allocation inside the closure aborts the test.

use ogs_plugin::test_signal::{Source, TestSignal, WavClip, PATTERNS};

fn clip(name: &str) -> Box<WavClip> {
    Box::new(WavClip {
        name: name.to_string(),
        samples: (0..4800).map(|i| (i as f32 * 0.01).sin() * 0.2).collect(),
        sample_rate: 44_100.0,
        truncated: false,
    })
}

#[test]
fn rendering_and_switching_never_allocate() {
    for sr in [44_100.0, 48_000.0, 96_000.0] {
        let mut t = TestSignal::new();
        t.prepare(sr);
        let mut buf = vec![0.0f32; 512];
        let first = clip("a.wav");
        let second = clip("b.wav");

        // The old clip is returned out of the closure and freed after it.
        let returned = assert_no_alloc::assert_no_alloc(|| {
            for i in 0..PATTERNS.len() {
                t.set_state(true, Source::Pattern(i));
                for _ in 0..200 {
                    t.render(&mut buf);
                }
                t.set_state(false, Source::Pattern(i));
                t.render(&mut buf);
            }
            t.reset();
            assert!(t.swap_clip(first).is_none());
            t.set_state(true, Source::Clip);
            for _ in 0..50 {
                t.render(&mut buf);
            }
            let old = t.swap_clip(second);
            for _ in 0..50 {
                t.render(&mut buf);
            }
            old
        });
        assert_eq!(returned.unwrap().name, "a.wav");
        assert!(buf.iter().all(|v| v.is_finite()));
    }
}

/// Guards the guard: the checker must actually catch an allocation, or the
/// test above would pass vacuously.
#[test]
fn the_checker_is_active() {
    let caught = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "allocating_child", "--ignored", "--nocapture"])
        .output()
        .unwrap();
    assert!(!caught.status.success());
}

#[test]
#[ignore = "run by the_checker_is_active in a child process"]
fn allocating_child() {
    assert_no_alloc::assert_no_alloc(|| {
        let v: Vec<u8> = Vec::with_capacity(64);
        std::hint::black_box(v);
    });
}
