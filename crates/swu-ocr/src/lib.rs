use std::io::{Cursor, IsTerminal, Write};
use swu_core::{CaptchaOutcome, CaptchaSolver, ErrorCategory, SwuError};

/// Render an image for the person at the terminal. No answer is inferred.
pub fn render_image(bytes: &[u8]) -> Result<String, SwuError> {
    let invalid = || {
        SwuError::new(
            ErrorCategory::CaptchaFailed,
            "image",
            "图片无效或过大",
            false,
        )
    };
    if bytes.len() > 1024 * 1024 {
        return Err(invalid());
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| invalid())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(512);
    limits.max_alloc = Some(4 * 1024 * 1024);
    reader.limits(limits);
    let img = reader
        .decode()
        .map_err(|_| invalid())?
        .thumbnail(76, 36)
        .to_luma8();
    let (mut min_luma, mut max_luma) = (255u8, 0u8);
    for p in img.pixels() {
        min_luma = min_luma.min(p[0]);
        max_luma = max_luma.max(p[0]);
    }
    let threshold = if max_luma.saturating_sub(min_luma) > 16 {
        u8::try_from((u16::from(min_luma) + u16::from(max_luma)) / 2).unwrap_or(150)
    } else {
        150
    };
    let mut out = String::new();
    for y in (0..img.height()).step_by(2) {
        for x in 0..img.width() {
            let top = img.get_pixel(x, y)[0] < threshold;
            let bottom = y + 1 < img.height() && img.get_pixel(x, y + 1)[0] < threshold;
            out.push(match (top, bottom) {
                (true, true) => '#',
                (true, false) => '\'',
                (false, true) => '.',
                _ => ' ',
            });
        }
        out.push('\n');
    }
    Ok(out)
}
pub struct PromptSolver;
impl CaptchaSolver for PromptSolver {
    fn is_interactive(&self) -> bool {
        true
    }
    fn solve(&self, bytes: &[u8]) -> Result<CaptchaOutcome, SwuError> {
        if !std::io::stdin().is_terminal() || !std::io::stderr().is_terminal() {
            return Ok(CaptchaOutcome::Cancelled);
        }
        let io_error = || {
            SwuError::new(
                ErrorCategory::CaptchaFailed,
                "prompt",
                "终端输入失败",
                false,
            )
        };
        let image = render_image(bytes)?;
        write!(std::io::stderr(), "{image}请输入图中的验证码（回车取消） ")
            .map_err(|_| io_error())?;
        std::io::stderr().flush().map_err(|_| io_error())?;
        let mut line = String::new();
        std::io::stdin()
            .read_line(&mut line)
            .map_err(|_| io_error())?;
        let code = line.trim();
        if code.is_empty() {
            return Ok(CaptchaOutcome::Cancelled);
        }
        if !(3..=12).contains(&code.len()) || !code.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(io_error());
        }
        Ok(CaptchaOutcome::Answer {
            code: code.into(),
            confidence: None,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, ImageFormat, Luma};

    #[test]
    fn invalid_image() {
        assert!(render_image(b"bad").is_err());
    }

    #[test]
    fn renders_single_width_ascii_within_80_columns() {
        let mut img = GrayImage::from_pixel(120, 40, Luma([255]));
        for y in 10..30 {
            for x in 20..40 {
                img.put_pixel(x, y, Luma([20]));
            }
        }
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
            .unwrap();
        let art = render_image(&png).unwrap();
        assert!(art.is_ascii());
        assert!(art.contains('#'));
        assert!(art.lines().all(|line| line.len() <= 76));
    }
}
