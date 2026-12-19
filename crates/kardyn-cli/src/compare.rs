//! Compare capture PNGs without a graphics device.
use anyhow::{Context, Result, ensure};
use kardyn_render::{RgbaImage, assets::decode_png_file};
use std::path::{Path, PathBuf};

#[derive(clap::Args, Default)]
pub(super) struct Options {
    /// Compare the saved frame against a baseline PNG.
    #[arg(long, value_name = "BASELINE.png")]
    compare: Option<PathBuf>,
    /// Allow this much absolute difference per RGBA channel (0..255, default 0).
    #[arg(long, requires = "compare")]
    pixel_threshold: Option<u8>,
    /// Allow this fraction of pixels to differ (0..1, default 0).
    #[arg(long, requires = "compare", value_parser = parse_ratio)]
    max_diff_ratio: Option<f64>,
}

fn parse_ratio(raw: &str) -> Result<f64> {
    let ratio: f64 = raw.parse()?;
    ensure!((0.0..=1.0).contains(&ratio), "expected a ratio from 0 to 1");
    Ok(ratio)
}

impl Options {
    pub(super) fn baseline(&self, out: &Path) -> Result<Option<RgbaImage>> {
        let Some(path) = &self.compare else {
            return Ok(None);
        };
        let image = decode_png_file(path)
            .with_context(|| format!("cannot read baseline {}", path.display()))?;
        ensure!(
            !out.try_exists()? || !same_file::is_same_file(out, path)?,
            "--out and --compare must refer to different files"
        );
        Ok(Some(image))
    }

    pub(super) fn check(&self, baseline: &RgbaImage, out: &Path) -> Result<()> {
        let actual = decode_png_file(out)?;
        let (changed, total) = differences(baseline, &actual, self.pixel_threshold.unwrap_or(0))?;
        let ratio = changed as f64 / total as f64;
        let limit = self.max_diff_ratio.unwrap_or(0.);
        let passed = ratio <= limit;
        let status = if passed { "PASS" } else { "FAIL" };
        println!("{status} {changed}/{total} pixels differ, ratio={ratio}, max={limit}");
        ensure!(passed, "capture exceeds --max-diff-ratio");
        Ok(())
    }
}

fn differences(expected: &RgbaImage, actual: &RgbaImage, threshold: u8) -> Result<(usize, usize)> {
    ensure!(
        (expected.width, expected.height) == (actual.width, actual.height),
        "dimension mismatch, baseline {}x{}, capture {}x{}",
        expected.width,
        expected.height,
        actual.width,
        actual.height
    );
    let expected = expected.pixels.as_chunks::<4>().0;
    let actual = actual.pixels.as_chunks::<4>().0;
    let changed = expected
        .iter()
        .zip(actual)
        .filter(|(a, b)| (0..4).any(|i| a[i].abs_diff(b[i]) > threshold))
        .count();
    Ok((changed, expected.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    fn fixture() -> RgbaImage {
        RgbaImage {
            width: 2,
            height: 1,
            pixels: vec![24, 80, 9, 255, 0, 0, 0, 255],
        }
    }

    #[test]
    fn counts_each_pixel_once_including_alpha_and_allows_exact_threshold() {
        let a = fixture();
        let mut b = fixture();
        assert_eq!(differences(&a, &b, 0).unwrap(), (0, 2));
        b.pixels[0..3].copy_from_slice(&[21, 81, 12]);
        assert_eq!(differences(&a, &b, 2).unwrap(), (1, 2));
        assert_eq!(differences(&a, &b, 3).unwrap(), (0, 2));
        b.pixels[7] = 0;
        assert_eq!(differences(&a, &b, 3).unwrap(), (1, 2));
        assert_eq!(differences(&a, &b, 255).unwrap(), (0, 2));
        b.width = 1;
        b.height = 2;
        assert!(differences(&a, &b, 0).is_err());
    }

    #[test]
    fn rejects_bad_thresholds_and_requires_a_baseline() {
        let parse = |flags: &[&str]| {
            crate::Cli::try_parse_from(
                ["kardyn", "capture", "scene.toml", "--out", "out.png"]
                    .into_iter()
                    .chain(flags.iter().copied()),
            )
        };
        assert!(parse(&[]).is_ok());
        for flag in ["--pixel-threshold", "--max-diff-ratio"] {
            assert!(parse(&[flag, "0"]).is_err());
        }
        for value in ["NaN", "inf", "-0.1", "1.01"] {
            assert!(parse(&["--compare", "a.png", "--max-diff-ratio", value]).is_err());
        }
        assert!(parse(&["--compare", "a.png", "--pixel-threshold", "256"]).is_err());
        assert!(
            parse(&[
                "--compare",
                "a.png",
                "--pixel-threshold",
                "255",
                "--max-diff-ratio",
                "1"
            ])
            .is_ok()
        );
    }

    #[test]
    fn grayscale_sixteen_bit_baseline_is_normalized_to_rgba8() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("gray.png");
        let mut png = png::Encoder::new(std::fs::File::create(&path).unwrap(), 2, 1);
        png.set_color(png::ColorType::Grayscale);
        png.set_depth(png::BitDepth::Sixteen);
        png.write_header()
            .unwrap()
            .write_image_data(&[50, 1, 201, 0])
            .unwrap();
        let image = decode_png_file(&path).unwrap();
        assert_eq!(image.pixels, [50, 50, 50, 255, 201, 201, 201, 255]);
    }

    #[test]
    fn checks_ratio_boundary_and_protects_the_baseline() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("baseline.png");
        let out = dir.path().join("capture.png");
        let mut options = Options {
            compare: Some(path.clone()),
            ..Default::default()
        };
        assert!(options.baseline(&out).is_err());
        std::fs::write(&path, b"bad png").unwrap();
        assert!(options.baseline(&out).is_err());
        for (file, alpha) in [(&path, 255), (&out, 254)] {
            let mut png = png::Encoder::new(std::fs::File::create(file).unwrap(), 2, 1);
            png.set_color(png::ColorType::Rgba);
            png.set_depth(png::BitDepth::Eight);
            let mut pixels = fixture().pixels;
            pixels[7] = alpha;
            png.write_header()
                .unwrap()
                .write_image_data(&pixels)
                .unwrap();
        }
        assert!(options.baseline(&path).is_err());
        let alias = dir.path().join("alias.png");
        std::fs::hard_link(&path, &alias).unwrap();
        assert!(options.baseline(&alias).is_err());
        let image = options.baseline(&out).unwrap().unwrap();
        assert!(options.check(&image, &out).is_err());
        options.max_diff_ratio = Some(0.5);
        assert!(options.check(&image, &out).is_ok());
        options.max_diff_ratio = Some(0.499);
        assert!(options.check(&image, &out).is_err());
    }
}
