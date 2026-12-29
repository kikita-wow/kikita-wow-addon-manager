// Generated from checked addon packages. Do not edit independently.
use crate::Release;
pub fn release(folder: &str) -> Option<Release> {
    let (version, digest, bytes): (&str, &str, &'static [u8]) = match folder {
        "KikitaWoWWhoFilter" => (
            "1.2.0",
            "834216d02ec850e8ba8b0dddd82eba992421d9844a54dd9c1a65510d1e622208",
            include_bytes!("../bundled/kikita-wow-who-filter.zip"),
        ),
        "KikitaWoWInventory" => (
            "2.1.0",
            "15ab36f84f803bda10a07d35ca0a72a226003e4be0fcd616721711fe870842ce",
            include_bytes!("../bundled/kikita-wow-inventory.zip"),
        ),
        "KikitaWoWAddonCenter" => (
            "1.0.0",
            "16faf351028a51f3f7424efaf9ca189d06e00419071f97aa613dd45a8a84b5ad",
            include_bytes!("../bundled/kikita-wow-addon-center.zip"),
        ),
        "KikitaWoWVoiceInput" => (
            "0.2.2",
            "ea10349d200c98c31b3aaf030ab0ddc0c9638d329dd7650d56882e6b4e1aeea9",
            include_bytes!("../bundled/KikitaWoWVoice.exe"),
        ),
        _ => return None,
    };
    Some(Release {
        version: version.into(),
        url: String::new(),
        digest: digest.into(),
        bundled: Some(bytes),
    })
}
