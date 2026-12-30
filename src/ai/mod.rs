//! The assistant: a chat in which a language model the user connects (a service with their key, or
//! a model running on their computer) plays music and takes care of playlists.

pub mod chat;
pub mod keys;
pub mod logos;
pub mod tools;
pub mod wire;

/// The services and local programs the assistant can talk to.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Provider {
    Gemini,
    OpenAi,
    Anthropic,
    OpenRouter,
    Ollama,
    LmStudio,
    /// Any server with the OpenAI API, such as llama.cpp's.
    Custom,
}

impl Provider {
    pub const ALL: [Provider; 7] = [
        Provider::Gemini,
        Provider::OpenAi,
        Provider::Anthropic,
        Provider::OpenRouter,
        Provider::Ollama,
        Provider::LmStudio,
        Provider::Custom,
    ];
    /// What the settings and the credential store call it.
    pub fn id(self) -> &'static str {
        match self {
            Provider::Gemini => "gemini",
            Provider::OpenAi => "openai",
            Provider::Anthropic => "anthropic",
            Provider::OpenRouter => "openrouter",
            Provider::Ollama => "ollama",
            Provider::LmStudio => "lmstudio",
            Provider::Custom => "custom",
        }
    }
    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }
    pub fn label(self) -> &'static str {
        match self {
            Provider::Gemini => "Google Gemini",
            Provider::OpenAi => "OpenAI",
            Provider::Anthropic => "Anthropic",
            Provider::OpenRouter => "OpenRouter",
            Provider::Ollama => "Ollama",
            Provider::LmStudio => "LM Studio",
            Provider::Custom => "llama.cpp / outro",
        }
    }
    /// Runs on the user's own machine or network: its address can be changed and a key is
    /// optional. The others have a fixed address, so their key is never sent anywhere else.
    pub fn local(self) -> bool {
        matches!(self, Provider::Ollama | Provider::LmStudio | Provider::Custom)
    }
    pub fn default_url(self) -> &'static str {
        match self {
            Provider::Gemini => "https://generativelanguage.googleapis.com/v1beta/openai",
            Provider::OpenAi => "https://api.openai.com/v1",
            Provider::Anthropic => "https://api.anthropic.com/v1",
            Provider::OpenRouter => "https://openrouter.ai/api/v1",
            Provider::Ollama => "http://127.0.0.1:11434/v1",
            Provider::LmStudio => "http://127.0.0.1:1234/v1",
            Provider::Custom => "http://127.0.0.1:8080/v1",
        }
    }
    /// Where the user makes a key, or gets the program.
    pub fn help_url(self) -> &'static str {
        match self {
            Provider::Gemini => "https://aistudio.google.com/apikey",
            Provider::OpenAi => "https://platform.openai.com/api-keys",
            Provider::Anthropic => "https://console.anthropic.com/settings/keys",
            Provider::OpenRouter => "https://openrouter.ai/keys",
            Provider::Ollama => "https://ollama.com/download",
            Provider::LmStudio => "https://lmstudio.ai",
            Provider::Custom => "https://github.com/ggml-org/llama.cpp",
        }
    }
}

/// One model of one provider, ready to be asked.
#[derive(Clone, Debug)]
pub struct Endpoint {
    pub provider: Provider,
    pub url: String,
    pub key: Option<String>,
    pub model: String,
}

/// The address to use for `provider`: the user's for a local one, else its own.
pub fn url_of(provider: Provider, saved: Option<&String>) -> String {
    saved
        .filter(|url| provider.local() && !url.trim().is_empty())
        .map_or_else(|| provider.default_url().to_string(), |url| url.trim().trim_end_matches('/').to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_services_address_cannot_be_changed() {
        let other = "http://example.test/v1/".to_string();
        assert_eq!(url_of(Provider::OpenAi, Some(&other)), Provider::OpenAi.default_url());
        assert_eq!(url_of(Provider::Ollama, Some(&other)), "http://example.test/v1");
        assert_eq!(url_of(Provider::Ollama, Some(&" ".to_string())), Provider::Ollama.default_url());
    }
}
