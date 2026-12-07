use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Smime,
    OpenPgp,
}

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Smime => "S/MIME",
            Self::OpenPgp => "OpenPGP",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Protection {
    pub protocol: Option<Protocol>,
    pub sign: bool,
    pub encrypt: bool,
}

impl Protection {
    pub fn is_requested(&self) -> bool {
        self.protocol.is_some() && (self.sign || self.encrypt)
    }
}
