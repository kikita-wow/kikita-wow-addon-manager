// Generated from checked addon packages. Do not edit independently.
use crate::Release;
pub fn release(folder: &str) -> Option<Release> {
    let (version, digest, bytes): (&str, &str, &'static [u8]) = match folder {
        "KikitaWoWVoiceInput" => (
            "0.3.0",
            "f1c5f5e22b0479fb55ebe23b5204fd02bb0883c049831b231e637b049171015a",
            include_bytes!("../bundled/kikita-wow-voice-input.zip"),
        ),
        "KikitaWoWWhoFilter" => (
            "0.2.0",
            "4854bcae138674103a4afe365a83d7212f3f7495cc36aa80851948a442f62a91",
            include_bytes!("../bundled/kikita-wow-who-filter.zip"),
        ),
        "KikitaWoWInventory" => (
            "0.2.1",
            "1e98100eb210f5b409c71eb126f2f1cbb8670330850e1b92be7f21d0dc139c0c",
            include_bytes!("../bundled/kikita-wow-inventory.zip"),
        ),
        "KikitaWoWAddonCenter" => (
            "0.2.0",
            "c65c61c9ba9c5020f30ce2951a3b346ccb253180129ab23da521f800d0258b34",
            include_bytes!("../bundled/kikita-wow-addon-center.zip"),
        ),
        "KikitaWoWUI" => (
            "0.1.0",
            "0d19022e9ab99aed9804426f9bcfee58eb0ab4b848fdc9ef06d12e2c07b85c84",
            include_bytes!("../bundled/kikita-wow-ui.zip"),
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
