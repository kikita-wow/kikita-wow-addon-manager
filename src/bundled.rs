// Generated from checked addon packages. Do not edit independently.
use crate::Release;
pub fn release(folder: &str) -> Option<Release> {
    let (version, digest, bytes): (&str, &str, &'static [u8]) = match folder {
        "KikitaWoWVoiceInput" => (
            "0.4.0",
            "169b8b4edb116928e061e607b0a53f184f7bd249b96f8de36ea18e743e46ef59",
            include_bytes!("../bundled/kikita-wow-voice-input.zip"),
        ),
        "KikitaWoWWhoFilter" => (
            "0.3.0",
            "3d57a0d90736aff4dc5f9fcc16d9f20c8310af535988c98cbda3c40f397fe2b7",
            include_bytes!("../bundled/kikita-wow-who-filter.zip"),
        ),
        "KikitaWoWInventory" => (
            "0.3.0",
            "d8c70f5427ef2a4d0217d4f08ce063198d3066c2877b700f4e39cac38951dd94",
            include_bytes!("../bundled/kikita-wow-inventory.zip"),
        ),
        "KikitaWoWAddonCenter" => (
            "0.3.0",
            "4f04c4c182c7ee1481576b6c1b455a7db953450d83892c1b68bb71c775027e06",
            include_bytes!("../bundled/kikita-wow-addon-center.zip"),
        ),
        "KikitaWoWUI" => (
            "0.2.0",
            "be5e5dc9011d5d23720949e1b28f0b4ab2f443bee32052e5a63d6e38f7c16dc1",
            include_bytes!("../bundled/kikita-wow-ui.zip"),
        ),
        "KikitaWoWAdvancedLogin" => (
            "0.1.0",
            "640a388ca0af2937f33dbe3609d642edecfb82beb7d384c04f7a2fd6ecbe5c13",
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
