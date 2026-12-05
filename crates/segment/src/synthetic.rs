//! A synthetic SAM 3 checkpoint for measurements that cannot use the real one.
//!
//! The `facebook/sam3` weights are gated (SAM License), so a machine that may not download them
//! cannot run the model at all. This writes a model folder with the same tensors (names and
//! shapes come from building the model itself) filled with deterministic pseudo-random values,
//! plus a small stand-in vocabulary. Its masks mean nothing, but the same file gives the same
//! numbers on every run, so `examples/sam3_measure.rs` can show whether a change to the tensor
//! library (a candle update) alters the arithmetic, the time or the memory of the real graph.
//!
//! `LOCALPHOTO_SAM3_SYNTHETIC=<empty folder> cargo test -p localphoto-segment --release -- --ignored writes_a_synthetic_checkpoint`
//! (3.4 GB on disk).

use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use candle_core::{DType, Device, Shape, Tensor};
use candle_nn::VarBuilder;
use candle_nn::var_builder::SimpleBackend;

/// Notes every tensor the model asks for (name → shape) and answers with zeros.
#[derive(Clone, Default)]
struct Recorder(Arc<Mutex<BTreeMap<String, Vec<usize>>>>);

impl SimpleBackend for Recorder {
    fn get(&self, s: Shape, name: &str, _h: candle_nn::Init, dtype: DType, dev: &Device) -> candle_core::Result<Tensor> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(name.to_string(), s.dims().to_vec());
        Tensor::zeros(s, dtype, dev)
    }

    fn get_unchecked(&self, name: &str, _dtype: DType, _dev: &Device) -> candle_core::Result<Tensor> {
        candle_core::bail!("the synthetic checkpoint needs a shape for {name}")
    }

    fn contains_tensor(&self, _name: &str) -> bool {
        true
    }
}

/// Every tensor of the model, by building each part once against a [`Recorder`].
fn tensors() -> BTreeMap<String, Vec<usize>> {
    let rec = Recorder::default();
    let vb = || VarBuilder::from_backend(Box::new(rec.clone()), DType::F32, Device::Cpu);
    drop(crate::vit::Vit::new(vb().pp("detector_model.vision_encoder.backbone")).unwrap());
    drop(crate::neck::Neck::new(vb().pp("tracker_neck")).unwrap());
    drop(crate::tracker::Tracker::new(vb().pp("tracker_model")).unwrap());
    drop(crate::detector::Detector::new(vb().pp("detector_model")).unwrap());
    rec.0.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn fnv1a(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3))
}

/// xorshift64*: a value in −1..1 per call.
fn next(state: &mut u64) -> f32 {
    *state ^= *state >> 12;
    *state ^= *state << 25;
    *state ^= *state >> 27;
    let bits = (state.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 40) as u32;
    bits as f32 / (1u32 << 23) as f32 - 1.0
}

/// The value scale of a tensor: matrices and kernels keep the variance of what flows through them
/// (uniform ±√(3 / fan-in)); a one-dimensional `weight` is a normalisation gain near 1, any other
/// one-dimensional tensor a bias near 0.
fn scale(name: &str, shape: &[usize]) -> (f32, f32) {
    match shape {
        [_] if name.ends_with(".weight") => (1.0, 0.1),
        [_] | [] => (0.0, 0.1),
        [_, rest @ ..] => (0.0, (3.0 / rest.iter().product::<usize>().max(1) as f32).sqrt()),
    }
}

/// Write the model folder: `model.safetensors`, `vocab.json`, `merges.txt`.
fn write(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    let all = tensors();
    let mut header = serde_json::Map::new();
    let mut at = 0u64;
    for (name, shape) in &all {
        let len = shape.iter().product::<usize>() as u64 * 4;
        header.insert(name.clone(), serde_json::json!({"dtype": "F32", "shape": shape, "data_offsets": [at, at + len]}));
        at += len;
    }
    let header = serde_json::to_vec(&header).unwrap();
    let mut f = BufWriter::with_capacity(8 << 20, std::fs::File::create(dir.join(crate::WEIGHTS_FILE)).unwrap());
    f.write_all(&(header.len() as u64).to_le_bytes()).unwrap();
    f.write_all(&header).unwrap();
    for (name, shape) in &all {
        let (mean, spread) = scale(name, shape);
        let mut state = fnv1a(name) | 1;
        for _ in 0..shape.iter().product::<usize>() {
            f.write_all(&(mean + spread * next(&mut state)).to_le_bytes()).unwrap();
        }
    }
    f.flush().unwrap();
    // a stand-in vocabulary: single letters, as a word's inside and as its end, and no merges
    let mut vocab = serde_json::Map::new();
    for (i, c) in ('a'..='z').enumerate() {
        vocab.insert(c.to_string(), serde_json::json!(i + 1));
        vocab.insert(format!("{c}</w>"), serde_json::json!(i + 101));
    }
    std::fs::write(dir.join("vocab.json"), serde_json::to_vec(&vocab).unwrap()).unwrap();
    std::fs::write(dir.join("merges.txt"), "#version: 0.2\n").unwrap();
}

#[test]
fn the_value_scale_follows_the_tensor_kind() {
    assert_eq!(scale("a.layer_norm.weight", &[1024]), (1.0, 0.1));
    assert_eq!(scale("a.bias", &[1024]), (0.0, 0.1));
    let (mean, spread) = scale("a.weight", &[8, 3, 2, 2]);
    assert!(mean == 0.0 && (spread - 0.5).abs() < 1e-6);
    let mut s = fnv1a("a.weight") | 1;
    let v: Vec<f32> = (0..1000).map(|_| next(&mut s)).collect();
    assert!(v.iter().all(|x| (-1.0..1.0).contains(x)) && v.iter().any(|x| *x > 0.5) && v.iter().any(|x| *x < -0.5));
    let mut again = fnv1a("a.weight") | 1;
    assert_eq!(v[0], next(&mut again), "the same name gives the same values");
}

#[test]
#[ignore = "writes 3.4 GB: set LOCALPHOTO_SAM3_SYNTHETIC to an empty folder"]
fn writes_a_synthetic_checkpoint() {
    let Some(dir) = std::env::var_os("LOCALPHOTO_SAM3_SYNTHETIC") else {
        localphoto_testkit::skip!(Model, "set LOCALPHOTO_SAM3_SYNTHETIC to the folder to write");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    write(&dir);
    assert!(crate::is_model_dir(&dir));
    // the model loads from it: every tensor is there with the shape the code asks for
    let mut model = crate::Sam3::load_cpu(&dir).unwrap();
    model.tracker_parts().unwrap();
    model.detector_parts().unwrap();
}
