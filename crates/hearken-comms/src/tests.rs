use super::*;

fn vowel(tick: usize) -> Frame {
    std::array::from_fn(|i| {
        let t = (tick * SAMPLES + i) as f32 / RATE as f32;
        let f = std::f32::consts::TAU * (119. * t + 7. * t * t);
        let contour = (std::f32::consts::PI * t * 2.).sin().abs();
        contour
            * (0.12 * f.sin()
                + 0.07 * (2. * f).sin()
                + 0.1 * (5. * f).sin()
                + 0.06 * (9. * f).sin())
    })
}

fn power(frame: &Frame) -> f32 {
    frame.iter().map(|x| x * x).sum::<f32>() / SAMPLES as f32
}

#[test]
fn push_to_talk_requires_focus_and_a_fresh_press() {
    let mut v = Voice::default();
    let f = vowel(10);
    assert!(v.capture(&f).unwrap().is_none());
    v.set_mode(TransmitMode::PushToTalk);
    v.set_ptt(true);
    v.set_focused(true);
    assert!(v.capture(&f).unwrap().is_none());
    v.set_ptt(true);
    assert!(v.capture(&f).unwrap().is_some());
    v.set_focused(false);
    assert!(!v.is_transmitting());
    assert!(v.capture(&f).unwrap().is_none());
    v.set_focused(true);
    assert!(v.capture(&f).unwrap().is_none());
    v.set_ptt(true);
    v.set_ptt(false);
    assert!(v.capture(&f).unwrap().is_none());
}

#[test]
fn activation_is_opt_in_and_releases() {
    let mut v = Voice::default();
    v.set_focused(true);
    let quiet = [0.; SAMPLES];
    assert!(v.capture(&vowel(10)).unwrap().is_none());
    v.set_mode(TransmitMode::VoiceActivation);
    assert!(v.capture(&quiet).unwrap().is_none());
    assert!(v.capture(&vowel(10)).unwrap().is_some());
    assert!(v.is_transmitting());
    for _ in 0..12 {
        assert!(v.capture(&quiet).unwrap().is_some());
    }
    assert!(v.capture(&quiet).unwrap().is_none());
    v.set_mode(TransmitMode::Muted);
    assert!(v.capture(&vowel(10)).unwrap().is_none());
}

#[test]
fn round_trip_reorders_wraps_and_conceals_loss() {
    let mut encoder = Encoder::new().unwrap();
    let mut v = Voice::default();
    let mut clean = Voice::default();
    let mut pcm = Vec::new();
    let start = u32::MAX - 2;
    let packets: Vec<_> = (0..75)
        .map(|i| encoder.encode(&vowel(i)).unwrap())
        .collect();
    for (i, p) in packets.iter().enumerate() {
        let sequence = start.wrapping_add(i as u32);
        clean.receive("a", sequence, p).unwrap();
        if i % 2 == 1 {
            v.receive("a", sequence, p).unwrap();
            v.receive("a", sequence, p).unwrap();
            if i != 13 {
                v.receive("a", sequence.wrapping_sub(1), &packets[i - 1])
                    .unwrap();
            }
        } else if i == 74 {
            v.receive("a", sequence, p).unwrap();
        }
        let mix = v.render();
        // First arrival is one tick later for the reordered stream.
        let expected = if i == 0 {
            [0.; SAMPLES]
        } else {
            clean.render()
        };
        if i < 15 {
            assert!(mix == expected, "unexpected playout at tick {i}");
        }
        if (8..=18).contains(&i) {
            assert!(power(&mix) > 0.0001, "missing audio at {i}");
        }
        assert!(mix.iter().all(|x| x.is_finite() && x.abs() <= 1.));
        pcm.extend(
            mix.into_iter()
                .flat_map(|x| ((x * 32767.) as i16).to_le_bytes()),
        );
    }
    assert!(v.take_error().is_none());
    for _ in 0..8 {
        v.render();
    }
    assert!(v.speakers.is_empty());
    if let Some(path) = std::env::var_os("HEARKEN_TEST_PCM") {
        std::fs::write(path, pcm).unwrap();
    }
}

#[test]
fn receive_gain_and_reset_are_independent_of_transmit() {
    let mut v = Voice::default();
    let mut other = Voice::default();
    v.set_mode(TransmitMode::PushToTalk);
    v.set_focused(true);
    v.set_ptt(true);
    v.set_volume(0.25);
    for i in 0..8 {
        let p = v.capture(&vowel(10 + i)).unwrap().unwrap();
        for name in ["one", "two"] {
            v.receive(name, i as u32, &p).unwrap();
        }
        other.receive("one", i as u32, &p).unwrap();
        let out = v.render();
        assert_eq!(out, other.render().map(|x| x * 0.5));
        if i == 7 {
            assert!(power(&out) > 0.00001);
        }
    }
    v.reset_receive();
    assert_eq!(v.render(), [0.; SAMPLES]);
}

#[test]
fn reject_invalid_packets_and_limit_speakers_and_backlog() {
    let mut v = Voice::default();
    for p in [&[][..], &[0; 1276], &[0], &[0x0c]] {
        assert!(v.receive("a", 0, p).is_err());
    }
    let p = Encoder::new().unwrap().encode(&vowel(10)).unwrap();
    for n in 0..MAX_SPEAKERS {
        v.receive(&format!("{n}"), 0, &p).unwrap();
    }
    assert!(v.receive("extra", 0, &p).is_err());
    for i in 1..100 {
        v.receive("0", i, &p).unwrap();
        assert!(v.speakers["0"].pending.len() <= WINDOW as usize);
    }
}

#[test]
fn short_ptt_gap_preserves_resumed_speech_and_reorders_loss() {
    for gap in 1..=3 {
        let mut source = Voice::default();
        source.set_focused(true);
        source.set_mode(TransmitMode::PushToTalk);
        source.set_ptt(true);
        let mut listener = Voice::default();
        let first = source.capture(&vowel(9)).unwrap().unwrap();
        listener.receive("a", 0, &first).unwrap();
        for _ in 0..3 {
            listener.render();
        }
        source.set_ptt(false);
        for _ in 0..gap {
            assert!(source.capture(&vowel(10)).unwrap().is_none());
            listener.render();
        }
        source.set_ptt(true);
        let packets: Vec<_> = (10..14)
            .map(|i| source.capture(&vowel(i)).unwrap().unwrap())
            .collect();
        listener.receive("a", 1, &packets[0]).unwrap();
        listener.receive("a", 4, &packets[3]).unwrap();
        listener.receive("a", 2, &packets[1]).unwrap();
        // Packet 3 is lost. One 20 ms render per tick.
        for _ in 0..2 {
            listener.render();
        }
        for seq in 1..=4 {
            let frame = listener.render();
            assert!(power(&frame) > 0.00001, "gap {gap}, packet {seq}");
            assert_eq!(listener.speakers["a"].next, seq + 1);
        }
    }
}

#[test]
fn malformed_lengths_and_muted_packets_never_reach_playout() {
    let mut v = Voice::default();
    // Two 10 ms VBR frames with no length byte for the first.
    assert!(v.receive("a", 0, &[0x02]).is_err());
    assert!(v.speakers.is_empty());
    let p = Encoder::new().unwrap().encode(&vowel(10)).unwrap();
    v.receive("a", 1, &p).unwrap();
    v.set_volume(0.);
    v.receive("a", 2, &p).unwrap();
    v.set_volume(1.);
    assert!(v.speakers.is_empty());
    for _ in 0..5 {
        assert_eq!(power(&v.render()), 0.);
    }
}
