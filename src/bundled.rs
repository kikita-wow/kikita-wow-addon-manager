// Generated from checked addon packages. Do not edit independently.
use crate::Release;
pub fn release(folder: &str) -> Option<Release> {
    let (version, digest, bytes): (&str, &str, &'static [u8]) = match folder {
        "KikitaWoWWhoFilter" => (
            "0.1.0",
            "b2390c8113048e4da42251c642756108007c0360830697b218b03ccb80162023",
            include_bytes!("../bundled/kikita-wow-who-filter.zip"),
        ),
        "KikitaWoWInventory" => (
            "0.1.0",
            "e81f1a75a0a75560e307c481d384dc713f52f9e895a621ec33006d56236bb2cc",
            include_bytes!("../bundled/kikita-wow-inventory.zip"),
        ),
        "KikitaWoWAddonCenter" => (
            "0.1.0",
            "6b2b99ed316f493ba5f4f91127e8d11684b3192ab863adc8130be673d8501829",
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
