use std::time::{Duration, Instant};

use hearken_audio::*;

const TRAFFIC: Bus = Bus("traffic");

fn impulse(direction: f32, rate: f32) -> Vec<[f32; 2]> {
    let control = HeadphoneSource::default();
    control.set_azimuth(direction);
    let mut frames = vec![[0.0; 2]; 512];
    frames[0] = [1.0; 2];
    control.processor().process(&mut frames, rate);
    frames
}

fn energy(frames: &[[f32; 2]], ear: usize) -> f32 {
    frames.iter().map(|frame| frame[ear].powi(2)).sum()
}

#[test]
fn a_bypassed_processor_preserves_stereo_exactly() {
    let control = HeadphoneSource::default();
    let mut dsp = control.processor();
    let original = [[0.2, 0.4], [-0.5, -0.1], [-0.7, 0.2]];
    let mut frames = original;
    dsp.process(&mut frames, 48_000.0);
    assert_eq!(frames, original);
    control.set_azimuth(-90.0);
    dsp.process(&mut frames, 48_000.0);
    control.bypass();
    dsp.process(&mut [[0.0; 2]; 480], 48_000.0);
    let mut after = original;
    dsp.process(&mut after, 48_000.0);
    assert_eq!(after, original);

    // Switching it back on must not echo the old sound.
    control.set_azimuth(60.0);
    let mut silence = [[0.0; 2]; 1024];
    dsp.process(&mut silence, 48_000.0);
    assert_eq!(silence, [[0.0; 2]; 1024]);
}

#[test]
fn opposite_sides_exchange_ears_and_the_far_ear_arrives_later() {
    for rate in [8_000.0, 32_000.0, 44_100.0, 48_000.0, 96_000.0, 192_000.0] {
        let right = impulse(90.0, rate);
        let left = impulse(-90.0, rate);
        for (a, b) in right.iter().zip(&left) {
            assert_eq!(*a, [b[1], b[0]]);
        }
        let peak = |ear: usize| {
            right
                .iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a[ear].abs().total_cmp(&b[ear].abs()))
                .unwrap()
                .0 as f32
        };
        let delay_ms = (peak(0) - peak(1)) * 1000.0 / rate;
        assert!((0.45..0.85).contains(&delay_ms), "{rate}: {delay_ms}");
        assert!(energy(&right, 1) > energy(&right, 0));
        assert!(energy(&right, 0) > 0.005, "both ears hear the pass");
    }
}

#[test]
fn front_and_back_stay_centered_but_have_distinct_spectra() {
    let front = impulse(0.0, 48_000.0);
    let back = impulse(180.0, 48_000.0);
    assert!(front.iter().chain(&back).all(|f| f[0] == f[1]));
    let distance: f32 = front
        .iter()
        .zip(&back)
        .map(|(a, b)| (a[0] - b[0]).powi(2))
        .sum();
    assert!(distance > 0.05);
    assert_eq!(back, impulse(-180.0, 48_000.0));
    assert_eq!(front, impulse(720.0, 48_000.0));
    assert_eq!(impulse(271.5, 48_000.0), impulse(-88.5, 48_000.0));
}

#[test]
fn updates_are_continuous_across_measurements_and_the_rear_seam() {
    for angle in [0.0, 5.0, 90.0, 165.0, 180.0] {
        let a = impulse(angle - 0.001, 44_100.0);
        let b = impulse(angle + 0.001, 44_100.0);
        for (a, b) in a.iter().zip(&b) {
            for ear in 0..2 {
                assert!((a[ear] - b[ear]).abs() < 0.003);
            }
        }
    }
}

#[test]
fn changing_direction_mid_note_glides_and_finishes_even_with_repeated_updates() {
    let control = HeadphoneSource::default();
    control.set_azimuth(-90.0);
    let mut dsp = control.processor();
    dsp.process(&mut [[0.2; 2]; 100], 48_000.0);
    let mut frames = [[0.2; 2]; 768];
    for block in frames.chunks_mut(64) {
        control.set_azimuth(90.0);
        dsp.process(block, 48_000.0);
    }
    assert!(frames[0][0] > frames[0][1]);
    assert!(frames[700][1] > frames[700][0]);
    assert_eq!(frames[700], frames[767]);
    for pair in frames.windows(2) {
        assert!((pair[0][0] - pair[1][0]).abs() < 0.004);
    }
}

#[test]
fn switching_devices_flushes_the_old_delay_and_retains_the_angle() {
    let control = HeadphoneSource::default();
    control.set_azimuth(83.0);
    let mut dsp = control.processor();
    dsp.process(&mut [[0.25; 2]; 170], 44_100.0);
    let mut fresh = [[0.0; 2]; 512];
    fresh[0] = [1.0; 2];
    dsp.process(&mut fresh, 96_000.0);
    assert_eq!(fresh.as_slice(), impulse(83.0, 96_000.0));
    for rate in [0.0, -1.0, f32::NAN, f32::INFINITY, 384_000.0] {
        let mut original = [[-0.25, 0.25]; 4];
        dsp.process(&mut original, rate);
        assert_eq!(original, [[-0.25, 0.25]; 4]);
    }
    for angle in [f32::INFINITY, f32::NEG_INFINITY, f32::NAN] {
        control.set_azimuth(angle);
        assert_eq!(control.azimuth(), None);
    }
}

#[test]
fn a_deferred_device_restores_only_the_designated_loop_with_its_insert() {
    let (backend, recorder) = RecordingBackend::new();
    let mut audio = Audio::deferred(
        move || Ok(Box::new(backend) as Box<dyn Backend>),
        Box::new(MemoryClips::default()),
    );
    let source = HeadphoneSource::default();
    audio.set_bus_insert(TRAFFIC, Some(Insert::Headphones(source.clone())));
    let car = audio.start_loop("car", None, TRAFFIC);
    let rain = audio.start_loop("rain", None, Bus::AMBIENCE);
    source.set_azimuth(-38.0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while audio.opening() && Instant::now() < deadline {
        audio.update(&|_| false);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(audio.is_playing(car) && audio.is_playing(rain));
    assert!(recorder.inserted(recorder.channel_of("car").unwrap()));
    assert!(!recorder.inserted(recorder.channel_of("rain").unwrap()));
    let Some(Insert::Headphones(current)) = audio.bus_insert(TRAFFIC) else {
        panic!("lost headphone control")
    };
    assert_eq!(current.azimuth(), Some(-38.0));
}

#[cfg(feature = "kira")]
#[test]
fn a_live_kira_loop_moves_between_ears_and_returns_to_ordinary_stereo() {
    let backend = KiraBackend::offline(48_000)
        .unwrap()
        .with_pan_law(PanLaw::Balance);
    let mut audio = Audio::new(Box::new(backend), Box::new(MemoryClips::default()));
    let control = HeadphoneSource::default();
    let noise: Vec<f32> = (0..8_192)
        .map(|n| (n * 7_919 % 1_000) as f32 / 5120.0 - 0.1)
        .collect();
    let clip = hearken_synth::wav_bytes(&noise, 48_000).into();
    control.set_azimuth(70.0);
    audio.set_bus_insert(TRAFFIC, Some(Insert::Headphones(control.clone())));
    let sound = audio.play_clip("car", clip, TRAFFIC, Start::LOOP);
    let a = audio.render(4_096).unwrap();
    assert!(energy(&a, 1) > 2.0 * energy(&a, 0));
    control.set_azimuth(-70.0);
    let b = audio.render(4_096).unwrap();
    assert!(energy(&b[512..], 0) > 2.0 * energy(&b[512..], 1));
    control.bypass();
    let c = audio.render(4_096).unwrap();
    assert!(c[512..].iter().all(|frame| frame[0] == frame[1]));
    assert!(energy(&c, 1) > 0.01);
    assert!(audio.is_playing(sound));
}
