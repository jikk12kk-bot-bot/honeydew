//! The stem separation model against Spleeter itself (`.github/workflows/stems-model.yml`): ignored unless
//! `HONEYDEW_STEMS_MODEL` (the converted `.hdst`), `HONEYDEW_STEMS_CLIP` (a WAV) and `HONEYDEW_STEMS_REF` (the folder of
//! Spleeter's `<stem>.wav` for it) are set. Run with `cargo test --release --test stems_model -- --ignored --nocapture`.

use std::sync::atomic::AtomicBool;
use std::time::Instant;

use honeydew_audio::sample::{SampleData, decode};
use honeydew_audio::stems::{Extension, Model, separate};

fn wav(path: &str) -> SampleData {
    decode(&std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"))).expect(path)
}

/// Signal to error, dB, over both channels (as far as both run).
fn snr(reference: &SampleData, ours: &SampleData) -> f64 {
    let pairs = |r: &[f32], o: &[f32]| -> (f64, f64) {
        (r.iter().zip(o)).fold((0.0, 0.0), |(s, e), (&a, &b)| {
            let (a, b) = (f64::from(a), f64::from(b));
            (s + a * a, e + (a - b) * (a - b))
        })
    };
    let (mut s, mut e) = pairs(&reference.left, &ours.left);
    if let (Some(r), Some(o)) = (&reference.right, &ours.right) {
        let (s2, e2) = pairs(r, o);
        (s, e) = (s + s2, e + e2);
    }
    10.0 * (s / e.max(1e-30)).log10()
}

#[test]
#[ignore = "needs the converted model and Spleeter's stems"]
fn the_model_separates_as_spleeter_does() {
    let var = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("{name} is not set"));
    let (model, clip, reference) = (
        var("HONEYDEW_STEMS_MODEL"),
        var("HONEYDEW_STEMS_CLIP"),
        var("HONEYDEW_STEMS_REF"),
    );
    let started = Instant::now();
    let file = std::fs::File::open(&model).expect("model");
    let model = Model::read(std::io::BufReader::new(file)).expect("a stem model");
    println!("read {:?} in {:?}", model.stems, started.elapsed());
    let clip = wav(&clip);
    let started = Instant::now();
    let stems = separate(
        &model,
        &clip,
        Extension::Zeros,
        &|done, of| println!("segment {done}/{of} at {:?}", started.elapsed()),
        &AtomicBool::new(false),
    )
    .expect("stems");
    let seconds = clip.frames() as f64 / f64::from(clip.sample_rate);
    println!(
        "{seconds:.1} s of audio separated in {:?}",
        started.elapsed()
    );
    let mut worst = f64::INFINITY;
    for (name, ours) in model.stems.iter().zip(&stems) {
        let theirs = wav(&format!("{reference}/{name}.wav"));
        let db = snr(&theirs, ours);
        println!("{name}: {db:.1} dB from Spleeter's");
        worst = worst.min(db);
    }
    assert!(worst > 20.0, "a stem is {worst:.1} dB from Spleeter's");
}
