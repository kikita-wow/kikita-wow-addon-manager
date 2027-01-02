//! Все адреса GitHub — только здесь.

pub const API: &str = "https://api.github.com";
pub const WEB: &str = "https://github.com";

/// Хосты, куда разрешены запросы и перенаправления.
pub const HOSTS: &[&str] = &[
    "api.github.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "raw.githubusercontent.com",
    "media.githubusercontent.com",
];

/// Основы адресов; подменяются только в тестах.
#[derive(Clone, Debug)]
pub struct Endpoints {
    pub api: String,
    pub web: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            api: API.into(),
            web: WEB.into(),
        }
    }
}

impl Endpoints {
    pub fn releases(&self, repo: &str) -> String {
        format!("{}/repos/{repo}/releases?per_page=20", self.api)
    }

    /// Обязательное начало адреса файла релиза этого репозитория.
    pub fn download_prefix(&self, repo: &str) -> String {
        format!("{}/{repo}/releases/download/", self.web)
    }
}
