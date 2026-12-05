//! Measures SAM 3 on fixed images and keeps what it computed, so two builds can be compared
//! (before and after a change to the tensor library, for instance).
//!
//! `cargo run -p localphoto-segment --release --example sam3_measure -- run <model dir> <out dir> <image.ppm>...`
//! writes, per image, the backbone features, the logits of a one-click and a two-click mask and
//! the detector's answers to two descriptions as raw little-endian `f32` files, and `times.tsv`.
//! `... -- compare <out dir a> <out dir b>` then says how far the two runs are apart.
//!
//! Images are binary PPM (`P6`, 8 bits per channel). The model folder is the real checkpoint or
//! the synthetic one (`src/synthetic.rs`); peak memory is read from outside the process.

use std::path::{Path, PathBuf};
use std::time::Instant;

use localphoto_segment::{Click, Sam3};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A binary PPM: (rgb, width, height).
fn read_ppm(path: &Path) -> Res<(Vec<u8>, usize, usize)> {
    let b = std::fs::read(path)?;
    let mut pos = 0;
    let mut field = || -> Res<String> {
        while b.get(pos).is_some_and(|c| c.is_ascii_whitespace()) {
            pos += 1;
        }
        let start = pos;
        while b.get(pos).is_some_and(|c| !c.is_ascii_whitespace()) {
            pos += 1;
        }
        Ok(String::from_utf8(b.get(start..pos).ok_or("truncated header")?.to_vec())?)
    };
    if field()? != "P6" {
        return Err(format!("{}: not a binary PPM", path.display()).into());
    }
    let (w, h, max): (usize, usize, usize) = (field()?.parse()?, field()?.parse()?, field()?.parse()?);
    let data = b.get(pos + 1..).ok_or("no pixels")?;
    if max != 255 || data.len() != w * h * 3 {
        return Err(format!("{}: expected {w}x{h} 8-bit RGB", path.display()).into());
    }
    Ok((data.to_vec(), w, h))
}

fn save(dir: &Path, name: &str, values: &[f32]) -> Res<()> {
    let bytes: Vec<u8> = values.iter().flat_map(|v| v.to_le_bytes()).collect();
    Ok(std::fs::write(dir.join(format!("{name}.f32")), bytes)?)
}

fn load(path: &Path) -> Res<Vec<f32>> {
    Ok(std::fs::read(path)?.as_chunks::<4>().0.iter().map(|c| f32::from_le_bytes(*c)).collect())
}

fn run(model_dir: &Path, out: &Path, images: &[PathBuf]) -> Res<()> {
    std::fs::create_dir_all(out)?;
    let mut times = String::from("image\tstep\tms\n");
    let mut note = |image: &str, step: &str, t: Instant| times.push_str(&format!("{image}\t{step}\t{}\n", t.elapsed().as_millis()));
    let t = Instant::now();
    let mut model = Sam3::load(model_dir)?;
    note("-", "load", t);
    eprintln!("device: {:?}", model.device());
    for path in images {
        let stem = path.file_stem().and_then(|s| s.to_str()).ok_or("image name")?.to_string();
        let (rgb, w, h) = read_ppm(path)?;
        let t = Instant::now();
        let mut enc = model.encode(&rgb, w, h)?;
        note(&stem, "encode", t);
        save(out, &format!("{stem}.backbone"), &enc.backbone().flatten_all()?.to_vec1::<f32>()?)?;
        let one = [Click { x: 0.5, y: 0.5, positive: true }];
        let two = [Click { x: 0.35, y: 0.6, positive: true }, Click { x: 0.8, y: 0.2, positive: false }];
        for (name, clicks) in [("click1", &one[..]), ("click2", &two[..])] {
            let t = Instant::now();
            let p = model.segment_clicks(&mut enc, clicks)?;
            note(&stem, name, t);
            save(out, &format!("{stem}.{name}"), &p.logits)?;
            save(out, &format!("{stem}.{name}.score"), &[p.score])?;
        }
        for text in ["sky", "person"] {
            let t = Instant::now();
            let d = model.detect(&mut enc, text)?;
            note(&stem, text, t);
            save(out, &format!("{stem}.{text}.masks"), &d.masks.flatten_all()?.to_vec1::<f32>()?)?;
            save(out, &format!("{stem}.{text}.semantic"), &d.semantic)?;
            let mut rest = d.logits.clone();
            rest.push(d.presence);
            rest.extend(d.boxes.iter().flatten());
            save(out, &format!("{stem}.{text}.queries"), &rest)?;
        }
        eprintln!("{stem}: done");
    }
    std::fs::write(out.join("times.tsv"), &times)?;
    eprint!("{times}");
    Ok(())
}

/// Per file: values, bit-identical or not, largest difference (absolute and relative to the
/// largest value of `a`), values that are not finite, and how many differ in sign (a mask is
/// where a logit is above zero).
fn compare(a: &Path, b: &Path) -> Res<()> {
    let mut names: Vec<_> =
        std::fs::read_dir(a)?.filter_map(|e| e.ok()).map(|e| e.file_name()).filter(|n| n.to_string_lossy().ends_with(".f32")).collect();
    names.sort();
    println!("file\tvalues\tidentical\tmax_abs_diff\trelative\tnot_finite\tsign_differs");
    let mut all_identical = true;
    for name in names {
        let (x, y) = (load(&a.join(&name))?, load(&b.join(&name))?);
        if x.len() != y.len() {
            println!("{}\t{} vs {}\tLENGTH DIFFERS", name.to_string_lossy(), x.len(), y.len());
            all_identical = false;
            continue;
        }
        let identical = x.iter().zip(&y).all(|(p, q)| p.to_bits() == q.to_bits());
        all_identical &= identical;
        let scale = x.iter().fold(0f32, |m, v| m.max(v.abs())).max(1e-12);
        let diff = x.iter().zip(&y).fold(0f32, |m, (p, q)| m.max((p - q).abs()));
        let not_finite = x.iter().chain(&y).filter(|v| !v.is_finite()).count();
        let sign = x.iter().zip(&y).filter(|(p, q)| (**p > 0.0) != (**q > 0.0)).count();
        println!("{}\t{}\t{identical}\t{diff:.3e}\t{:.3e}\t{not_finite}\t{sign}", name.to_string_lossy(), x.len(), diff / scale);
    }
    println!("all identical: {all_identical}");
    Ok(())
}

fn main() -> Res<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["run", model, out, ..] if args.len() > 3 => run(Path::new(model), Path::new(out), &args[3..].iter().map(PathBuf::from).collect::<Vec<_>>()),
        ["compare", a, b] => compare(Path::new(a), Path::new(b)),
        _ => Err("usage: sam3_measure run <model dir> <out dir> <image.ppm>... | sam3_measure compare <dir a> <dir b>".into()),
    }
}
