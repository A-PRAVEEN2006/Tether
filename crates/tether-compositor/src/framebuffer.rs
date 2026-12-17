//! RGBA8 framebuffer representation and validation.

use thiserror::Error;

/// Errors returned when constructing or validating an [`RgbaFrame`].
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum FrameError {
    #[error("framebuffer dimensions must be non-zero (got {width}x{height})")]
    ZeroDimensions { width: u32, height: u32 },

    #[error("framebuffer byte length overflow for dimensions")]
    Overflow,

    #[error("framebuffer byte length mismatch: expected {expected} bytes, got {actual}")]
    SizeMismatch { expected: usize, actual: usize },
}

/// Tightly packed RGBA8 framebuffer destined for a compositor window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RgbaFrame {
    pub display_id: u32,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl RgbaFrame {
    /// Creates a validated RGBA8 framebuffer.
    pub fn new(
        display_id: u32,
        width: u32,
        height: u32,
        data: Vec<u8>,
    ) -> Result<Self, FrameError> {
        let expected = Self::expected_byte_len(width, height)?;
        if data.len() != expected {
            return Err(FrameError::SizeMismatch {
                expected,
                actual: data.len(),
            });
        }
        Ok(Self {
            display_id,
            width,
            height,
            data,
        })
    }

    /// Creates a solid-color RGBA8 framebuffer (useful for tests and initial clears).
    pub fn solid(
        display_id: u32,
        width: u32,
        height: u32,
        rgba: [u8; 4],
    ) -> Result<Self, FrameError> {
        let expected = Self::expected_byte_len(width, height)?;
        let pixel_count = expected / 4;
        let mut data = Vec::with_capacity(expected);
        for _ in 0..pixel_count {
            data.extend_from_slice(&rgba);
        }
        Ok(Self {
            display_id,
            width,
            height,
            data,
        })
    }

    /// Computes the expected byte length (`width * height * 4`), checking for zero or overflow.
    pub fn expected_byte_len(width: u32, height: u32) -> Result<usize, FrameError> {
        if width == 0 || height == 0 {
            return Err(FrameError::ZeroDimensions { width, height });
        }
        let pixels = (width as usize)
            .checked_mul(height as usize)
            .ok_or(FrameError::Overflow)?;
        pixels.checked_mul(4).ok_or(FrameError::Overflow)
    }

    /// Returns the row stride in bytes (`width * 4`).
    pub fn stride(&self) -> u32 {
        self.width.saturating_mul(4)
    }

    /// Returns `true` if dimensions are non-zero and `data.len()` matches `width * height * 4`.
    pub fn is_valid(&self) -> bool {
        Self::expected_byte_len(self.width, self.height)
            .map(|expected| self.data.len() == expected)
            .unwrap_or(false)
    }
}
