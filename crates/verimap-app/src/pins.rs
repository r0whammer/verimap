//! Named pins. This trial keeps them in memory only.

use glam::Vec3;

/// Longest pin name, in characters.
pub const MAX_NAME: usize = 60;
/// Most pins in one scan.
pub const MAX_PINS: usize = 500;

/// A named point on a surface.
#[derive(Debug, Clone, PartialEq)]
pub struct Pin {
    /// Label shown next to the pin.
    pub name: String,
    /// Position in scan units.
    pub position: Vec3,
}

/// Why a pin was not added.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum PinError {
    /// The name has no visible characters.
    #[error("Give the pin a name.")]
    NoName,
    /// The name is longer than [`MAX_NAME`].
    #[error("Use at most {MAX_NAME} characters.")]
    LongName,
    /// The scan already holds [`MAX_PINS`] pins.
    #[error("This scan already has {MAX_PINS} pins.")]
    Full,
    /// The position is not a usable number.
    #[error("That position cannot be used.")]
    BadPosition,
}

/// The pins of one scan.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Pins(Vec<Pin>);

impl Pins {
    /// Check and add a pin. A refused pin changes nothing.
    pub fn add(&mut self, name: &str, position: Vec3) -> Result<(), PinError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(PinError::NoName);
        }
        if name.chars().count() > MAX_NAME {
            return Err(PinError::LongName);
        }
        if self.0.len() >= MAX_PINS {
            return Err(PinError::Full);
        }
        if !position.is_finite() {
            return Err(PinError::BadPosition);
        }
        self.0.push(Pin {
            name: name.to_owned(),
            position,
        });
        Ok(())
    }

    /// Remove the pin at `index`, if there is one.
    pub fn remove(&mut self, index: usize) {
        if index < self.0.len() {
            self.0.remove(index);
        }
    }

    /// The pins in the order they were added.
    pub fn as_slice(&self) -> &[Pin] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adds_trimmed_names_and_removes_by_index() {
        let mut pins = Pins::default();
        assert_eq!(pins.add("  Door ", Vec3::ONE), Ok(()));
        assert_eq!(pins.add("Fenêtre", Vec3::ZERO), Ok(()));
        assert_eq!(pins.as_slice()[0].name, "Door");
        pins.remove(7);
        pins.remove(0);
        assert_eq!(pins.as_slice().len(), 1);
        assert_eq!(pins.as_slice()[0].name, "Fenêtre");
    }

    #[test]
    fn refuses_unusable_pins_without_changing_anything() {
        let mut pins = Pins::default();
        assert_eq!(pins.add(" \t", Vec3::ONE), Err(PinError::NoName));
        let long = "é".repeat(MAX_NAME + 1);
        assert_eq!(pins.add(&long, Vec3::ONE), Err(PinError::LongName));
        assert_eq!(pins.add("a", Vec3::NAN), Err(PinError::BadPosition));
        assert!(pins.as_slice().is_empty());
        assert_eq!(pins.add(&"é".repeat(MAX_NAME), Vec3::ONE), Ok(()));
        for _ in 1..MAX_PINS {
            assert_eq!(pins.add("a", Vec3::ONE), Ok(()));
        }
        assert_eq!(pins.add("a", Vec3::ONE), Err(PinError::Full));
    }
}
