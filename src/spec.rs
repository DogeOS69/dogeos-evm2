use core::{fmt, str::FromStr};

/// DogeOS fork selected by the caller's chain configuration.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[allow(non_camel_case_types)]
pub enum DogeOSSpecId {
    SHANGHAI = 1,
    BERNOULLI = 2,
    CURIE = 3,
    DARWIN = 4,
    EUCLID = 5,
    FEYNMAN = 6,
    GALILEO = 7,
    TSUKI = 8,
    /// Latest fork. Block execution should select the active fork explicitly.
    #[default]
    TSUKI_V2 = 9,
}

impl DogeOSSpecId {
    pub const fn try_from_u8(id: u8) -> Option<Self> {
        Some(match id {
            1 => Self::SHANGHAI,
            2 => Self::BERNOULLI,
            3 => Self::CURIE,
            4 => Self::DARWIN,
            5 => Self::EUCLID,
            6 => Self::FEYNMAN,
            7 => Self::GALILEO,
            8 => Self::TSUKI,
            9 => Self::TSUKI_V2,
            _ => return None,
        })
    }

    pub const fn enables(self, fork: Self) -> bool {
        self as u8 >= fork as u8
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::SHANGHAI => "Shanghai",
            Self::BERNOULLI => "bernoulli",
            Self::CURIE => "curie",
            Self::DARWIN => "darwin",
            Self::EUCLID => "euclid",
            Self::FEYNMAN => "feynman",
            Self::GALILEO => "galileo",
            Self::TSUKI => "tsuki",
            Self::TSUKI_V2 => "tsukiV2",
        }
    }
}

impl From<DogeOSSpecId> for evm2::SpecId {
    fn from(_: DogeOSSpecId) -> Self {
        Self::SHANGHAI
    }
}

impl From<DogeOSSpecId> for &'static str {
    fn from(spec: DogeOSSpecId) -> Self {
        spec.name()
    }
}

impl fmt::Display for DogeOSSpecId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// An unrecognized DogeOS fork name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParseDogeOSSpecIdError;

impl fmt::Display for ParseDogeOSSpecIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("unknown DogeOS fork")
    }
}

impl core::error::Error for ParseDogeOSSpecIdError {}

impl FromStr for DogeOSSpecId {
    type Err = ParseDogeOSSpecIdError;

    fn from_str(name: &str) -> Result<Self, Self::Err> {
        (Self::SHANGHAI as u8..=Self::TSUKI_V2 as u8)
            .filter_map(Self::try_from_u8)
            .find(|spec| spec.name() == name)
            .ok_or(ParseDogeOSSpecIdError)
    }
}
