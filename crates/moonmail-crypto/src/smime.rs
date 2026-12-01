//! S/MIME through the macOS Security framework (CMS). Identities and
//! certificates come from the user's keychains; private keys never leave them.
//!
//! Signature trust also requires the system email certificate policy.
//! CMS decryption searches the default Keychain list.
use {
    crate::{
        DetachedSignature, Encryptor, Opened, Opener, SignatureStatus, Signer, Verification,
        Verifier,
    },
    security_framework::{
        certificate::SecCertificate,
        cms::{CMSDecoder, CMSEncoder, SignedAttributes, cms_encode_content},
        identity::SecIdentity,
        item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult},
        os::macos::keychain::SecKeychain,
        policy::SecPolicy,
    },
    security_framework_sys::cms::{CMSCertificateChainMode, CMSSignerStatus},
};

#[derive(Debug, thiserror::Error)]
pub enum SmimeError {
    #[error("could not evaluate the email certificate policy")]
    Policy(#[from] std::io::Error),
    #[error("the Security framework rejected the S/MIME data")]
    Security(#[from] security_framework::base::Error),
    #[error(
        "could not open this S/MIME message: no keychain identity can decrypt it, or it is damaged"
    )]
    Unopenable,
    #[error("no S/MIME signing identity in the keychain for {0}")]
    NoIdentity(String),
    #[error("no S/MIME certificate in the keychain for {0}")]
    NoCertificate(String),
    #[error("the S/MIME certificate for {0} is not trusted for email, has expired or was revoked")]
    UntrustedCertificate(String),
    #[error("the S/MIME data carries no signature")]
    Unsigned,
}

/// `errSecItemNotFound`, and `errSecUnknownFormat`, which CMS finalization
/// returns both for a missing private key and for damaged data.
const MISSING_KEY: [i32; 2] = [-25300, -25257];

#[derive(Default)]
pub struct AppleSmime {
    keychains: Vec<SecKeychain>,
    anchors: Vec<SecCertificate>,
    serials: std::collections::BTreeMap<String, String>,
}

impl AppleSmime {
    /// Search the user's default keychain list and trust the system anchors.
    pub fn new() -> Self {
        Self::default()
    }

    /// Look up signing identities and recipient certificates only in these
    /// keychains, as tests do with a temporary keychain.
    pub fn with_keychains(mut self, keychains: Vec<SecKeychain>) -> Self {
        self.keychains = keychains;
        self
    }

    /// Trust these anchors in addition to the system's.
    pub fn with_anchors(mut self, anchors: Vec<SecCertificate>) -> Self {
        self.anchors = anchors;
        self
    }

    pub fn with_serials(mut self, serials: std::collections::BTreeMap<String, String>) -> Self {
        self.serials = serials;
        self
    }
    fn matches(&self, cert: &SecCertificate, address: &str) -> bool {
        binds(cert, address)
            && self
                .serials
                .get(&address.to_ascii_lowercase())
                .is_none_or(|s| serial(cert).eq_ignore_ascii_case(s))
    }
    fn search(&self, class: ItemClass) -> Result<Vec<Reference>, SmimeError> {
        let mut options = ItemSearchOptions::new();
        options.class(class).load_refs(true).limit(Limit::All);
        if !self.keychains.is_empty() {
            options.keychains(&self.keychains);
        }
        match options.search() {
            Ok(results) => Ok(results
                .into_iter()
                .filter_map(|result| match result {
                    SearchResult::Ref(reference) => Some(reference),
                    _ => None,
                })
                .collect()),
            Err(error) if error.code() == MISSING_KEY[0] => Ok(Vec::new()),
            Err(error) => Err(error.into()),
        }
    }

    fn identity(&self, sender: &str) -> Result<SecIdentity, SmimeError> {
        self.search(ItemClass::identity())?
            .into_iter()
            .find_map(|reference| match reference {
                Reference::Identity(identity) => identity
                    .certificate()
                    .is_ok_and(|certificate| self.matches(&certificate, sender))
                    .then_some(identity),
                _ => None,
            })
            .ok_or_else(|| SmimeError::NoIdentity(sender.to_owned()))
    }

    /// A recipient certificate that binds `address` and passes the S/MIME
    /// policy for it: chained to a trusted anchor, unexpired, unrevoked and
    /// usable for email. Any certificate can be added to a keychain, so an
    /// address match alone does not decide whom the message is readable by.
    fn certificate(&self, address: &str) -> Result<SecCertificate, SmimeError> {
        let candidates: Vec<SecCertificate> = self
            .search(ItemClass::certificate())?
            .into_iter()
            .filter_map(|reference| match reference {
                Reference::Certificate(certificate) => Some(certificate),
                Reference::Identity(identity) => identity.certificate().ok(),
                _ => None,
            })
            .filter(|certificate| self.matches(certificate, address))
            .collect();
        if candidates.is_empty() {
            return Err(SmimeError::NoCertificate(address.to_owned()));
        }
        for certificate in candidates {
            if crate::certificate_policy::trusted(
                std::slice::from_ref(&certificate),
                &self.anchors,
                Some(address),
            )? {
                return Ok(certificate);
            }
        }
        Err(SmimeError::UntrustedCertificate(address.to_owned()))
    }

    fn signer(&self, decoder: &CMSDecoder) -> Result<Verification, SmimeError> {
        let count = decoder.get_num_signers()?;
        if count == 0 {
            return Err(SmimeError::Unsigned);
        }
        let certificates = decoder.get_all_certs()?;
        let rank = |status: SignatureStatus| match status {
            SignatureStatus::Invalid => 0,
            SignatureStatus::UnknownKey => 1,
            SignatureStatus::Untrusted => 2,
            SignatureStatus::Valid => 3,
        };
        let mut worst: Option<Verification> = None;
        for index in 0..count {
            let checked = decoder.get_signer_status(index, &[SecPolicy::create_x509()])?;
            let mut trust = checked.sec_trust;
            let certificate = trust.chain().into_iter().next();
            let has_signer_cert = certificate.is_some();
            let status = match checked.signer_status {
                CMSSignerStatus::kCMSSignerValid => SignatureStatus::Valid,
                CMSSignerStatus::kCMSSignerInvalidCert
                    if certificates.is_empty() || !has_signer_cert =>
                {
                    SignatureStatus::UnknownKey
                },
                CMSSignerStatus::kCMSSignerInvalidCert => {
                    // errSecCertificateRevoked (-67635) or revoked trust result is Invalid.
                    let revoked = checked
                        .cert_verify_result
                        .as_ref()
                        .err()
                        .is_some_and(|err| err.code() == -67635);
                    if revoked {
                        SignatureStatus::Invalid
                    } else {
                        let anchored = !self.anchors.is_empty()
                            && trust.set_anchor_certificates(&self.anchors).is_ok()
                            && trust.set_trust_anchor_certificates_only(false).is_ok()
                            && trust.evaluate_with_error().is_ok();
                        if anchored {
                            SignatureStatus::Valid
                        } else {
                            SignatureStatus::Untrusted
                        }
                    }
                },
                CMSSignerStatus::kCMSSignerInvalidSignature => SignatureStatus::Invalid,
                _ if certificates.is_empty() || !has_signer_cert => SignatureStatus::UnknownKey,
                _ => SignatureStatus::Invalid,
            };
            let addresses = certificate
                .as_ref()
                .and_then(|certificate| certificate.email_addresses().ok())
                .filter(|addresses| !addresses.is_empty())
                .or_else(|| {
                    decoder
                        .get_signer_email_address(index)
                        .ok()
                        .map(|a| vec![a])
                })
                .unwrap_or_default();
            let mut unique: Vec<String> = Vec::with_capacity(addresses.len());
            for address in addresses {
                if !unique
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(&address))
                {
                    unique.push(address);
                }
            }
            let status = if status == SignatureStatus::Valid
                && !crate::certificate_policy::trusted(&trust.chain(), &self.anchors, None)?
            {
                SignatureStatus::Untrusted
            } else {
                status
            };
            let verification = Verification {
                details: certificate
                    .as_ref()
                    .map(|c| crate::certificate_policy::describe(c, &trust.chain()))
                    .unwrap_or_default(),
                certificate: certificate.as_ref().map(SecCertificate::to_der),
                status,
                signer: certificate
                    .map(|certificate| certificate.subject_summary())
                    .unwrap_or_default(),
                addresses: unique,
            };
            if worst
                .as_ref()
                .is_none_or(|current| rank(verification.status) < rank(current.status))
            {
                worst = Some(verification);
            }
        }
        worst.ok_or(SmimeError::Unsigned)
    }
}

fn serial(certificate: &SecCertificate) -> String {
    certificate
        .serial_number_bytes()
        .unwrap_or_default()
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect()
}

/// Add a public signer certificate without changing its trust settings.
pub fn remember_certificate(bytes: &[u8]) -> Result<(), SmimeError> {
    match SecCertificate::from_der(bytes)?.add_to_keychain(None) {
        Err(e) if e.code() == -25299 => Ok(()),
        result => Ok(result?),
    }
}

fn binds(certificate: &SecCertificate, address: &str) -> bool {
    certificate.email_addresses().is_ok_and(|addresses| {
        addresses
            .iter()
            .any(|candidate| candidate.eq_ignore_ascii_case(address))
    })
}

impl Verifier for AppleSmime {
    type Error = SmimeError;

    fn verify_detached(
        &self,
        content: &[u8],
        signature: &[u8],
    ) -> Result<Verification, SmimeError> {
        // Refuse non-SignedData (e.g., EnvelopedData attempting unconsented
        // Keychain decryption) and attached SignedData carrying embedded
        // eContent (which would verify embedded text instead of `content`).
        if !crate::cms::is_detached_signed_data(signature) {
            return Ok(Verification {
                certificate: None,
                details: String::new(),
                status: SignatureStatus::Invalid,
                signer: String::new(),
                addresses: Vec::new(),
            });
        }
        let decoder = CMSDecoder::create()?;
        decoder.update_message(signature)?;
        decoder.set_detached_content(content)?;
        decoder.finalize_message()?;
        self.signer(&decoder)
    }
}

impl Opener for AppleSmime {
    type Error = SmimeError;

    fn open(&self, payload: &[u8]) -> Result<Opened, SmimeError> {
        let unopenable = |error: security_framework::base::Error| {
            if MISSING_KEY.contains(&error.code()) {
                SmimeError::Unopenable
            } else {
                error.into()
            }
        };
        let decoder = CMSDecoder::create()?;
        decoder.update_message(payload).map_err(unopenable)?;
        decoder.finalize_message().map_err(unopenable)?;
        let encrypted = decoder.is_content_encrypted()?;
        let signature = match self.signer(&decoder) {
            Ok(verification) => Some(verification),
            Err(SmimeError::Unsigned) => None,
            Err(error) => return Err(error),
        };
        Ok(Opened {
            content: decoder.get_content()?,
            encrypted,
            signature,
        })
    }
}

impl Signer for AppleSmime {
    type Error = SmimeError;

    fn sign_detached(&self, sender: &str, content: &[u8]) -> Result<DetachedSignature, SmimeError> {
        let identity = self.identity(sender)?;
        let encoder = CMSEncoder::create()?;
        encoder.add_signers(&[identity])?;
        encoder.set_signer_algorithm(security_framework::cms::CMS_DIGEST_ALGORITHM_SHA256)?;
        encoder.set_has_detached_content(true)?;
        // Include the chain so recipients can build trust without a lookup.
        encoder.set_certificate_chain_mode(CMSCertificateChainMode::kCMSCertificateChain)?;
        encoder.add_signed_attributes(
            SignedAttributes::SIGNING_TIME
                | SignedAttributes::SMIME_CAPABILITIES
                | SignedAttributes::SMIME_ENCRYPTION_KEY_PREFS,
        )?;
        encoder.update_content(content)?;
        Ok(DetachedSignature {
            bytes: encoder.get_encoded_content()?,
            micalg: "sha-256".into(),
        })
    }
}

impl Encryptor for AppleSmime {
    type Error = SmimeError;

    fn encrypt(&self, recipients: &[String], content: &[u8]) -> Result<Vec<u8>, SmimeError> {
        let certificates = recipients
            .iter()
            .map(|address| self.certificate(address))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(cms_encode_content(
            &[],
            &certificates,
            None,
            false,
            SignedAttributes::empty(),
            content,
        )?)
    }
}
