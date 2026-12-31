// Generated from checked addon packages. Do not edit independently.
use crate::Release;
pub fn release(folder: &str) -> Option<Release> {
    let (version, digest, bytes): (&str, &str, &'static [u8]) = match folder {
        "KikitaWoWVoiceInput" => (
            "0.4.1",
            "44ffd6e3522e58eaa701631df402c712f03ad1437eeb0ddbf4d36b9e2e5988e8",
            include_bytes!("../bundled/kikita-wow-voice-input.zip"),
        ),
        "KikitaWoWWhoFilter" => (
            "0.3.1",
            "a42d8519c1795865fc7eb97e679af33e26c34563805935ccffee8172bf6e7ec7",
            include_bytes!("../bundled/kikita-wow-who-filter.zip"),
        ),
        "KikitaWoWInventory" => (
            "0.3.1",
            "054288479a172926f9f3144b2cdfe7b8ea84f7ac98b3cc63a8437acee2967df6",
            include_bytes!("../bundled/kikita-wow-inventory.zip"),
        ),
        "KikitaWoWAddonCenter" => (
            "0.3.1",
            "ca68a2946b7fe939ae4e8b7b3d4e3cdd99f88b4a9bb176a89b9e4f975c78bb3d",
            include_bytes!("../bundled/kikita-wow-addon-center.zip"),
        ),
        "KikitaWoWUI" => (
            "0.2.1",
            "45eb11eea51c6788f8fb945234385a1da1bde89b4530c21166e021ffd10e891a",
            include_bytes!("../bundled/kikita-wow-ui.zip"),
        ),
        "KikitaWoWAdvancedLogin" => (
            "0.1.1",
            "2dd48b91c3ed64928aea3743a29d028f72ba013f2e1af0bf74025cb5b7775b49",
            include_bytes!("../bundled/kikita-wow-advanced-login.zip"),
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
