use super::*;

#[test]
fn helper_accepts_only_single_msix_names() {
    assert!(valid_package_name("Texzi x64 % #.MSIX"));
    for name in [
        "",
        ".",
        "..",
        "bundle.msixbundle",
        "folder\\texzi.msix",
        "folder/texzi.msix",
        "C:texzi.msix",
        "C:\\texzi.msix",
        "texzi.msix:alternate",
        "texzi.msix\0",
    ] {
        assert!(!valid_package_name(name), "accepted {name:?}");
    }
}

#[test]
fn helper_requires_explicit_approval_after_its_first_packet() {
    let mut packet = Vec::new();
    write_packet(&mut packet, &Ready { error: None }).unwrap();
    let mut input = &packet[..];
    assert!(read_packet::<Ready>(&mut input).unwrap().error.is_none());
    assert!(!confirmed(&mut input).unwrap());

    packet.push(CONFIRM);
    let mut input = &packet[..];
    assert!(read_packet::<Ready>(&mut input).unwrap().error.is_none());
    assert!(confirmed(&mut input).unwrap());
    assert!(confirmed(&b"N"[..]).is_err());

    let too_large = (MAX_MESSAGE as u32 + 1).to_le_bytes();
    assert!(read_packet::<Ready>(&too_large[..]).is_err());
    let truncated = packet.len() - 2;
    assert!(read_packet::<Ready>(&packet[..truncated]).is_err());
}

#[test]
fn exact_download_fingerprint_and_msix_version_encoding_are_required() {
    let source = b"immutable MSIX bytes";
    let digest: [u8; 32] = Sha256::digest(source).into();
    let length = source.len() as u64;
    assert!(verify_bytes(&source[..], length, digest).is_ok());
    assert!(verify_bytes(&source[..], length - 1, digest).is_err());
    assert!(verify_bytes(&source[..], length + 1, digest).is_err());
    assert!(verify_bytes(&source[..], length, [0; 32]).is_err());
    assert_eq!(packed_version([1, 23, 456, 7890]), 0x0001_0017_01C8_1ED2);
}
