//! Apply Apple's email certificate policy using the system security tool.
//! The safe Security.framework bindings currently expose only basic X.509 and TLS policies.
use {
    security_framework::certificate::SecCertificate,
    std::{io::Write, process::Command},
};

/// Whether `chain` (leaf first) satisfies the S/MIME policy, optionally for
/// `address`. Revocation is checked by OCSP where the certificate names a
/// responder; an unreachable responder does not fail the check, as in Mail.
pub(crate) fn trusted(
    chain: &[SecCertificate],
    anchors: &[SecCertificate],
    address: Option<&str>,
) -> std::io::Result<bool> {
    if chain.is_empty() {
        return Ok(false);
    }
    let directory = tempfile::tempdir()?;
    let mut command = Command::new("/usr/bin/security");
    command.args(["verify-cert", "-q", "-L", "-R", "ocsp", "-p", "smime"]);
    if let Some(address) = address {
        command.arg("-n").arg(address);
    }
    for (index, (flag, cert)) in chain
        .iter()
        .map(|c| ("-c", c))
        .chain(anchors.iter().map(|c| ("-r", c)))
        .enumerate()
    {
        let path = directory.path().join(format!("{index}.der"));
        std::fs::File::create(&path)?.write_all(&cert.to_der())?;
        command.arg(flag).arg(path);
    }
    Ok(command.output()?.status.success())
}

pub(crate) fn describe(signer: &SecCertificate, chain: &[SecCertificate]) -> String {
    use sha2::{Digest, Sha256};
    let der = signer.to_der();
    let Ok((_, cert)) = x509_parser::parse_x509_certificate(&der) else {
        return signer.subject_summary();
    };
    let validity = cert.validity();
    let fingerprint = Sha256::digest(&der)
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":");
    let chain = chain
        .iter()
        .map(SecCertificate::subject_summary)
        .collect::<Vec<_>>()
        .join(" → ");
    format!(
        "Subject  {}\nIssuer  {}\nSerial  {}\nValid  {} – {}\nChain  {}\nSHA-256  {}",
        cert.subject(),
        cert.issuer(),
        cert.raw_serial_as_string(),
        validity.not_before,
        validity.not_after,
        chain,
        fingerprint
    )
}
