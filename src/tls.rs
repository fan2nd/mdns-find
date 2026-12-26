use anyhow::{Context, Result, ensure};
use rcgen::{CertificateParams, DnType, KeyPair};
use std::{collections::BTreeSet, fs, io::Write, path::Path};
use time::{Duration, OffsetDateTime};
use tokio_rustls::{
    TlsAcceptor,
    rustls::{
        ServerConfig,
        pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject},
    },
};
use x509_parser::prelude::{GeneralName, parse_x509_certificate};

fn names() -> Result<BTreeSet<String>> {
    let mut names = BTreeSet::from(["localhost".into(), "127.0.0.1".into(), "::1".into()]);
    let host = hostname::get()?.to_string_lossy().to_lowercase();
    names.insert(format!("{}.local", host.split('.').next().unwrap()));
    for interface in if_addrs::get_if_addrs()? {
        names.insert(interface.ip().to_string());
    }
    Ok(names)
}

fn load(dir: &Path, required: Option<&BTreeSet<String>>) -> Result<TlsAcceptor> {
    let chain =
        CertificateDer::pem_file_iter(dir.join("cert.pem"))?.collect::<Result<Vec<_>, _>>()?;
    let key = PrivateKeyDer::from_pem_file(dir.join("key.pem"))?;
    let (_, leaf) = parse_x509_certificate(chain.first().context("证书为空")?)
        .map_err(|_| anyhow::anyhow!("证书格式无效"))?;
    ensure!(leaf.validity().is_valid(), "证书已过期或尚未生效");
    if let Some(required) = required {
        let san = leaf.subject_alternative_name()?.context("缺少证书地址")?;
        let mut covered = BTreeSet::new();
        for name in &san.value.general_names {
            match name {
                GeneralName::DNSName(s) => {
                    covered.insert(s.to_string());
                }
                GeneralName::IPAddress(ip) => match ip.len() {
                    4 => {
                        covered.insert(
                            std::net::Ipv4Addr::from(<[u8; 4]>::try_from(*ip)?).to_string(),
                        );
                    }
                    16 => {
                        covered.insert(
                            std::net::Ipv6Addr::from(<[u8; 16]>::try_from(*ip)?).to_string(),
                        );
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        ensure!(required.is_subset(&covered), "本机地址有变化");
    }
    let config = ServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(chain, key)?;
    Ok(TlsAcceptor::from(std::sync::Arc::new(config)))
}

pub fn prepare(dir: &Path) -> Result<TlsAcceptor> {
    if dir.join("cert.pem").try_exists()? || dir.join("key.pem").try_exists()? {
        return load(dir, None).context("请检查自备证书 cert.pem 和配套私钥 key.pem");
    }
    let dir = dir.join("generated");
    let names = names()?;
    if let Ok(tls) = load(&dir, Some(&names)) {
        return Ok(tls);
    }
    fs::create_dir_all(&dir)?;
    let mut params = CertificateParams::new(names.into_iter().collect::<Vec<_>>())?;
    params
        .distinguished_name
        .push(DnType::CommonName, "MdnsFind");
    let now = OffsetDateTime::now_utc();
    params.not_before = now - Duration::minutes(5);
    params.not_after = now + Duration::days(365);
    let key = KeyPair::generate()?;
    let cert = params.self_signed(&key)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let tmp = dir.join(format!("key-{}.tmp", now.unix_timestamp_nanos()));
    options
        .open(&tmp)?
        .write_all(key.serialize_pem().as_bytes())?;
    fs::rename(tmp, dir.join("key.pem"))?;
    fs::write(dir.join("cert.pem"), cert.pem())?;
    load(&dir, None)
}

#[test]
fn certificates_and_recovery() -> Result<()> {
    let root = std::env::temp_dir().join(format!(
        "discover-{}",
        OffsetDateTime::now_utc().unix_timestamp_nanos()
    ));
    prepare(&root)?;
    let cert = root.join("generated/cert.pem");
    let original = fs::read(&cert)?;
    prepare(&root)?;
    assert_eq!(fs::read(&cert)?, original);
    fs::copy(cert, root.join("cert.pem"))?;
    assert!(prepare(&root).is_err());
    fs::write(root.join("key.pem"), KeyPair::generate()?.serialize_pem())?;
    assert!(prepare(&root).is_err());
    fs::copy(root.join("generated/key.pem"), root.join("key.pem"))?;
    prepare(&root)?;
    fs::remove_dir_all(root)?;
    Ok(())
}
