//! Which language of the app fits the language Windows is displayed in.
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    Ko,
    En,
}

impl Language {
    /// Korean for Korean, and English for every other language of Windows.
    pub const fn from_id(id: u16) -> Self {
        // The low ten bits are the language, and the ones above them its region.
        const KOREAN: u16 = 0x12;
        if id & 0x3ff == KOREAN {
            Self::Ko
        } else {
            Self::En
        }
    }

    /// For the display language that this person has chosen in Windows.
    #[cfg(windows)]
    pub fn of_windows() -> Self {
        use windows_sys::Win32::Globalization::GetUserDefaultUILanguage;
        // SAFETY: the call takes nothing and gives a number.
        Self::from_id(unsafe { GetUserDefaultUILanguage() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_in_korean_is_korean_and_in_any_other_language_english() {
        assert_eq!(Language::from_id(0x0412), Language::Ko);
        // American and British English, Japanese and German.
        for id in [0x0409, 0x0809, 0x0411, 0x0407] {
            assert_eq!(Language::from_id(id), Language::En);
        }
    }
}
