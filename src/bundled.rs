// Generated from checked addon packages. Do not edit independently.
use crate::Release;
pub fn release(folder: &str) -> Option<Release> {
    let (version, digest, bytes): (&str, &str, &'static [u8]) = match folder {
        "KikitaWoWVoiceInput" => (
            "0.2.2",
            "24748eaeb13c421a157f0ab8b507f9570b7d89f4a4d6f66df045ad8a0efea4d8",
            include_bytes!("../bundled/KikitaWoWVoice.exe"),
        ),
        "KikitaWoWWhoFilter" => (
            "0.1.0",
            "d69bf580da8260a4ad05b9ae5218bfbf77b3a607eb0636d63ed2d5047fb440c1",
            include_bytes!("../bundled/kikita-wow-who-filter.zip"),
        ),
        "KikitaWoWInventory" => (
            "0.1.0",
            "94601da851e5f9aaa18334257106e778a0fe612cba5a93058b4c91461ed1a588",
            include_bytes!("../bundled/kikita-wow-inventory.zip"),
        ),
        "KikitaWoWAddonCenter" => (
            "0.1.0",
            "f0d9ed43490bbd256a1ee31d52263089becdb10eb9bc4834b355208ce32dac81",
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
