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
        .thumbnail(100, 40)
        .to_luma8();
    let mut out = String::new();
    for y in (0..img.height()).step_by(2) {
        for x in 0..img.width() {
            let top = img.get_pixel(x, y)[0] < 150;
            let bottom = y + 1 < img.height() && img.get_pixel(x, y + 1)[0] < 150;
            out.push(match (top, bottom) {
                (true, true) => '█',
                (true, false) => '▀',
                (false, true) => '▄',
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
        write!(
            std::io::stderr(),
            "{image}请输入图中的四位数字（回车取消） "
        )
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
        if code.len() != 4 || !code.bytes().all(|b| b.is_ascii_digit()) {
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
    #[test]
    fn invalid_image() {
        assert!(render_image(b"bad").is_err());
    }
}
