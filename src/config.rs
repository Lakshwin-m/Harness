use std::collections::BTreeMap;
use std::env;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

fn default_enabled() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderFlavor {
    OpenRouter,
    Gemini,
    OpenAiCompatible,
}

impl ProviderFlavor {
    pub fn detect(name: &str, base_url: &str) -> Self {
        if name.eq_ignore_ascii_case("gemini")
            || base_url.contains("generativelanguage.googleapis.com")
        {
            Self::Gemini
        } else if name.eq_ignore_ascii_case("openrouter") || base_url.contains("openrouter.ai") {
            Self::OpenRouter
        } else {
            Self::OpenAiCompatible
        }
    }
}

pub const OPENROUTER_FREE_ROUTER: &str = "openrouter/free";

pub fn openrouter_model_is_free(model: &str) -> bool {
    model == OPENROUTER_FREE_ROUTER || model.ends_with(":free")
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProviderConfig {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub base_url: String,
    pub model: String,
    pub key_env: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerConfig {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env_vars: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub default_provider: String,
    pub max_turns: usize,
    pub input_token_budget: usize,
    pub providers: BTreeMap<String, ProviderConfig>,
    #[serde(default)]
    pub mcp_servers: BTreeMap<String, McpServerConfig>,
}

fn valid_mcp_server_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 32
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn validate_mcp_server(name: &str, server: &McpServerConfig) -> Result<()> {
    ensure!(
        valid_mcp_server_name(name),
        "MCP server name '{name}' must be 1-32 characters of letters, digits, '-' or '_'"
    );
    ensure!(
        !server.command.trim().is_empty() && !server.command.contains('\0'),
        "MCP server '{name}' has an invalid command"
    );
    ensure!(
        server.command.len() <= 4_096,
        "MCP server '{name}' command is too long"
    );
    ensure!(
        server.args.len() <= 64,
        "MCP server '{name}' has too many arguments (limit 64)"
    );
    for arg in &server.args {
        ensure!(
            !arg.contains('\0'),
            "MCP server '{name}' has an argument containing a NUL byte"
        );
        ensure!(
            arg.len() <= 4_096,
            "MCP server '{name}' has an argument that is too long"
        );
    }
    ensure!(
        server.env_vars.len() <= 64,
        "MCP server '{name}' has too many env_vars (limit 64)"
    );
    for env_name in &server.env_vars {
        ensure!(
            valid_env_name(env_name),
            "MCP server '{name}' has invalid env_vars entry '{env_name}'"
        );
    }
    Ok(())
}

impl Config {
    pub fn load(paths: &AppPaths) -> Result<Self> {
        let raw = fs::read_to_string(&paths.config_file).with_context(|| {
            format!(
                "failed to read config {} (run scripts/setup-wsl.sh or copy config/harness.toml there)",
                paths.config_file.display()
            )
        })?;
        let config: Config = toml::from_str(&raw)
            .with_context(|| format!("invalid config {}", paths.config_file.display()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(self.max_turns >= 1, "max_turns must be at least 1");
        ensure!(
            self.input_token_budget >= 1,
            "input_token_budget must be at least 1"
        );
        ensure!(!self.providers.is_empty(), "no providers are configured");
        ensure!(
            self.default_provider.trim() == self.default_provider,
            "default_provider contains surrounding whitespace"
        );

        let default = self
            .providers
            .get(&self.default_provider)
            .with_context(|| {
                format!(
                    "default_provider '{}' is not defined under [providers]",
                    self.default_provider
                )
            })?;
        ensure!(
            default.enabled,
            "default_provider '{}' is disabled",
            self.default_provider
        );

        for (name, server) in &self.mcp_servers {
            validate_mcp_server(name, server)?;
        }

        for (name, provider) in &self.providers {
            ensure!(!name.trim().is_empty(), "provider name cannot be empty");
            ensure!(
                valid_env_name(&provider.key_env),
                "provider '{name}' has invalid key_env '{}'",
                provider.key_env
            );

            let url = reqwest::Url::parse(provider.base_url.trim()).with_context(|| {
                format!(
                    "provider '{name}' has invalid base_url '{}'",
                    provider.base_url
                )
            })?;
            ensure!(
                matches!(url.scheme(), "https" | "http"),
                "provider '{name}' base_url must use http or https"
            );
            ensure!(
                url.host_str().is_some(),
                "provider '{name}' base_url must include a host"
            );

            if provider.enabled {
                ensure!(
                    !provider.model.trim().is_empty(),
                    "provider '{name}' is enabled but model is empty"
                );
            }
            ensure!(
                provider.model.trim() == provider.model,
                "provider '{name}' model contains surrounding whitespace"
            );

            if ProviderFlavor::detect(name, &provider.base_url) == ProviderFlavor::OpenRouter {
                ensure!(
                    openrouter_model_is_free(&provider.model),
                    "OpenRouter model '{}' for provider '{name}' must end in ':free' or be '{}'",
                    provider.model,
                    OPENROUTER_FREE_ROUTER
                );
            }
        }
        Ok(())
    }

    pub fn provider(&self, name: &str) -> Result<&ProviderConfig> {
        let provider = self
            .providers
            .get(name)
            .with_context(|| format!("unknown provider '{name}'"))?;
        ensure!(provider.enabled, "provider '{name}' is disabled");
        Ok(provider)
    }
}

pub fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() || c == '_' => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub home: PathBuf,
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub keys_file: PathBuf,
    pub state_dir: PathBuf,
    pub audit_dir: PathBuf,
    pub sessions_dir: PathBuf,
    pub logs_dir: PathBuf,
}

impl AppPaths {
    pub fn from_home(home: impl Into<PathBuf>) -> Self {
        let home = home.into();
        let config_dir = home.join(".config").join("harness");
        let state_dir = home.join(".harness");
        Self {
            config_file: config_dir.join("harness.toml"),
            keys_file: config_dir.join("keys.env"),
            audit_dir: state_dir.join("audit"),
            sessions_dir: state_dir.join("sessions"),
            logs_dir: state_dir.join("logs"),
            config_dir,
            state_dir,
            home,
        }
    }

    pub fn discover() -> Result<Self> {
        let harness_home = env::var_os("HARNESS_HOME");
        let home_env = env::var_os("HOME");
        let passwd_home = passwd_home_for_current_user();
        let home = resolve_home(harness_home, home_env, passwd_home)?;
        Ok(Self::from_home(home))
    }

    pub fn ensure_state_dirs(&self) -> Result<()> {
        for dir in [&self.audit_dir, &self.sessions_dir, &self.logs_dir] {
            create_private_dir(dir)?;
        }
        Ok(())
    }
}

pub fn resolve_home(
    harness_home: Option<std::ffi::OsString>,
    home_env: Option<std::ffi::OsString>,
    passwd_home: Option<PathBuf>,
) -> Result<PathBuf> {
    if let Some(value) = harness_home {
        let path = PathBuf::from(value);
        if is_posix_absolute(&path) {
            return Ok(path);
        }
        bail!("HARNESS_HOME must be an absolute POSIX path");
    }

    if let Some(value) = home_env {
        let path = PathBuf::from(value);
        if is_posix_absolute(&path) && path.is_dir() {
            return Ok(path);
        }
    }

    if let Some(path) = passwd_home {
        return Ok(path);
    }

    bail!("could not determine the Linux home directory; set HOME or HARNESS_HOME")
}

fn is_posix_absolute(path: &Path) -> bool {
    path.is_absolute() && path.to_string_lossy().starts_with('/')
}

fn passwd_home_for_current_user() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions and does not touch memory.
        let uid = unsafe { libc::getuid() };
        passwd_home_for_uid(uid, &fs::read_to_string("/etc/passwd").ok()?)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

fn passwd_home_for_uid(uid: u32, passwd: &str) -> Option<PathBuf> {
    passwd.lines().find_map(|line| {
        let mut fields = line.split(':');
        let _name = fields.next()?;
        let _password = fields.next()?;
        let entry_uid = fields.next()?.parse::<u32>().ok()?;
        let _gid = fields.next()?;
        let _gecos = fields.next()?;
        let home = fields.next()?;
        (entry_uid == uid && home.starts_with('/')).then(|| PathBuf::from(home))
    })
}

pub fn create_private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).with_context(|| format!("failed to create {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))
            .with_context(|| format!("failed to secure {}", path.display()))?;
    }
    Ok(())
}

#[derive(Clone, Default)]
pub struct Keys {
    values: BTreeMap<String, String>,
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Keys")
            .field("names", &self.values.keys().collect::<Vec<_>>())
            .finish()
    }
}

impl Keys {
    pub fn load(paths: &AppPaths) -> Result<Self> {
        let path = &paths.keys_file;
        if !path.exists() {
            return Ok(Self::default());
        }
        check_private_file(path)?;
        let raw = fs::read_to_string(path)
            .with_context(|| format!("failed to read keys file {}", path.display()))?;
        Self::parse(&raw).with_context(|| format!("invalid keys file {}", path.display()))
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let mut values = BTreeMap::new();
        for (index, original) in raw.lines().enumerate() {
            let line_no = index + 1;
            let line = original.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let line = line
                .strip_prefix("export ")
                .map(str::trim_start)
                .unwrap_or(line);
            let (name, value) = line
                .split_once('=')
                .with_context(|| format!("line {line_no}: expected NAME=VALUE"))?;
            let name = name.trim();
            ensure!(
                valid_env_name(name),
                "line {line_no}: invalid environment variable name '{name}'"
            );
            let value = parse_key_value(value.trim());
            ensure!(
                !value.contains('\0'),
                "line {line_no}: value contains a NUL byte"
            );
            values.insert(name.to_string(), value);
        }
        Ok(Self { values })
    }

    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.values
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
    }

    pub fn key_for(&self, provider: &ProviderConfig) -> Result<String> {
        self.key_for_with(provider, |name| env::var(name).ok())
    }

    fn key_for_with<F>(&self, provider: &ProviderConfig, env_lookup: F) -> Result<String>
    where
        F: Fn(&str) -> Option<String>,
    {
        if let Some(value) = env_lookup(&provider.key_env) {
            let value = value.trim().to_string();
            if !value.is_empty() {
                return Ok(value);
            }
        }
        if let Some(value) = self.get(&provider.key_env) {
            let value = value.trim().to_string();
            if !value.is_empty() {
                return Ok(value);
            }
        }
        bail!(
            "missing API key: set {} in the environment or in keys.env",
            provider.key_env
        )
    }

    pub fn secret_values(&self, config: &Config) -> Vec<String> {
        let mut secrets: Vec<String> = self
            .values
            .values()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .collect();
        for provider in config.providers.values() {
            if let Ok(value) = env::var(&provider.key_env) {
                let value = value.trim().to_string();
                if !value.is_empty() {
                    secrets.push(value);
                }
            }
        }
        secrets
    }
}

fn parse_key_value(raw: &str) -> String {
    if raw.len() >= 2 {
        let bytes = raw.as_bytes();
        if (bytes[0] == b'"' && bytes[raw.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[raw.len() - 1] == b'\'')
        {
            return raw[1..raw.len() - 1].to_string();
        }
    }
    raw.to_string()
}

fn check_private_file(path: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(path)
            .with_context(|| format!("failed to inspect {}", path.display()))?
            .permissions()
            .mode()
            & 0o777;
        ensure!(
            mode & 0o077 == 0,
            "{} is accessible by group/others (mode {:o}); run: chmod 600 {}",
            path.display(),
            mode,
            path.display()
        );
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let id = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "harness-config-{label}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn template() -> Config {
        let config: Config = toml::from_str(include_str!("../config/harness.toml")).unwrap();
        config.validate().unwrap();
        config
    }

    #[test]
    fn template_is_valid() {
        let config = template();
        assert_eq!(config.default_provider, "openrouter");
        assert_eq!(config.max_turns, 30);
        assert_eq!(config.input_token_budget, 5000);
        assert!(config.providers["openrouter"].enabled);
        assert!(config.providers["gemini"].enabled);
        assert!(!config.providers["openai"].enabled);
        assert_eq!(config.providers["openrouter"].model, OPENROUTER_FREE_ROUTER);
        assert!(config.mcp_servers.is_empty());
    }

    #[test]
    fn validates_mcp_server_configs() {
        let raw = r#"
default_provider = "openrouter"
max_turns = 30
input_token_budget = 5000

[providers.openrouter]
base_url = "https://openrouter.ai/api/v1"
model = "openrouter/free"
key_env = "OPENROUTER_API_KEY"

[mcp_servers.demo]
command = "python3"
args = ["server.py"]
env_vars = ["DEMO_TOKEN"]
"#;
        let config: Config = toml::from_str(raw).unwrap();
        config.validate().unwrap();
        assert_eq!(config.mcp_servers["demo"].command, "python3");
        assert_eq!(config.mcp_servers["demo"].env_vars, vec!["DEMO_TOKEN"]);

        let mut bad = config.clone();
        bad.mcp_servers.get_mut("demo").unwrap().env_vars = vec!["bad-name".into()];
        assert!(bad.validate().unwrap_err().to_string().contains("env_vars"));

        let mut bad = config.clone();
        bad.mcp_servers
            .insert("bad name".into(), config.mcp_servers["demo"].clone());
        assert!(bad.validate().unwrap_err().to_string().contains("name"));
    }

    #[test]
    fn rejects_unknown_fields() {
        let raw = format!(
            "{}\nunknown = true\n",
            include_str!("../config/harness.toml")
        );
        let error = toml::from_str::<Config>(&raw).unwrap_err().to_string();
        assert!(error.contains("unknown field"), "{error}");
    }

    #[test]
    fn rejects_non_free_openrouter_model() {
        let raw =
            include_str!("../config/harness.toml").replace(OPENROUTER_FREE_ROUTER, "z-ai/glm-5.3");
        let config: Config = toml::from_str(&raw).unwrap();
        let error = config.validate().unwrap_err().to_string();
        assert!(error.contains(":free"), "{error}");
    }

    #[test]
    fn accepts_free_openrouter_models_and_router() {
        assert!(openrouter_model_is_free("openrouter/free"));
        assert!(openrouter_model_is_free("good-model:free"));
        assert!(!openrouter_model_is_free("openrouter/free-paid"));
        assert!(!openrouter_model_is_free("good-model"));
    }

    #[test]
    fn rejects_missing_or_disabled_default() {
        let mut config = template();
        config.default_provider = "missing".into();
        assert!(
            config
                .validate()
                .unwrap_err()
                .to_string()
                .contains("not defined")
        );

        let mut config = template();
        config.providers.get_mut("openrouter").unwrap().enabled = false;
        assert!(
            config
                .validate()
                .unwrap_err()
                .to_string()
                .contains("disabled")
        );
    }

    #[test]
    fn rejects_bad_urls_and_env_names() {
        let mut config = template();
        config.providers.get_mut("openrouter").unwrap().base_url = "ftp://example.com".into();
        assert!(config.validate().unwrap_err().to_string().contains("http"));

        let mut config = template();
        config.providers.get_mut("gemini").unwrap().key_env = "not-valid".into();
        assert!(
            config
                .validate()
                .unwrap_err()
                .to_string()
                .contains("key_env")
        );
    }

    #[test]
    fn home_resolution_ignores_windows_style_home() {
        let passwd = PathBuf::from("/home/lakshwin");
        let resolved = resolve_home(
            None,
            Some(std::ffi::OsString::from("C:UsersLakshwin")),
            Some(passwd.clone()),
        )
        .unwrap();
        assert_eq!(resolved, passwd);

        let override_path = env::temp_dir();
        let resolved = resolve_home(
            Some(override_path.clone().into_os_string()),
            Some(std::ffi::OsString::from("/nonexistent-home")),
            Some(passwd),
        )
        .unwrap();
        assert_eq!(resolved, override_path);

        assert!(resolve_home(Some("relative".into()), None, None).is_err());
    }

    #[test]
    fn parses_passwd_entries() {
        let passwd =
            "root:x:0:0:root:/root:/bin/bash\nlakshwin:x:1000:1000::/home/lakshwin:/bin/bash\n";
        assert_eq!(
            passwd_home_for_uid(1000, passwd),
            Some(PathBuf::from("/home/lakshwin"))
        );
        assert_eq!(passwd_home_for_uid(42, passwd), None);
    }

    #[test]
    fn paths_are_user_scoped() {
        let paths = AppPaths::from_home("/home/testuser");
        assert_eq!(
            paths.config_file,
            PathBuf::from("/home/testuser/.config/harness/harness.toml")
        );
        assert_eq!(
            paths.keys_file,
            PathBuf::from("/home/testuser/.config/harness/keys.env")
        );
        assert_eq!(
            paths.audit_dir,
            PathBuf::from("/home/testuser/.harness/audit")
        );
        assert_eq!(
            paths.sessions_dir,
            PathBuf::from("/home/testuser/.harness/sessions")
        );
        assert_eq!(
            paths.logs_dir,
            PathBuf::from("/home/testuser/.harness/logs")
        );
    }

    #[test]
    fn parses_keys_file_without_executing() {
        let keys = Keys::parse(
            "# comment\n\nexport OPENROUTER_API_KEY='sk-or-v1-abcdefghij'\nGEMINI_API_KEY = \"gem-gem-gem-1234\"\n",
        )
        .unwrap();
        assert_eq!(keys.get("OPENROUTER_API_KEY"), Some("sk-or-v1-abcdefghij"));
        assert_eq!(keys.get("GEMINI_API_KEY"), Some("gem-gem-gem-1234"));
        assert!(!format!("{keys:?}").contains("sk-or-v1-abcdefghij"));
    }

    #[test]
    fn rejects_malformed_keys_file() {
        assert!(Keys::parse("NOT_A_PAIR\n").is_err());
        assert!(Keys::parse("not-valid-name=value\n").is_err());
    }

    #[test]
    fn key_lookup_prefers_env_then_file() {
        let config = template();
        let provider = &config.providers["openrouter"];
        let keys = Keys::parse("OPENROUTER_API_KEY=file-secret-1234\n").unwrap();

        let from_env = keys
            .key_for_with(provider, |_| Some("env-secret-1234".into()))
            .unwrap();
        assert_eq!(from_env, "env-secret-1234");

        let from_file = keys.key_for_with(provider, |_| Some("  ".into())).unwrap();
        assert_eq!(from_file, "file-secret-1234");

        let empty = Keys::parse("").unwrap();
        let missing = empty.key_for_with(provider, |_| None);
        assert!(missing.is_err());
    }

    #[test]
    fn keys_file_permissions_are_enforced() {
        use std::os::unix::fs::PermissionsExt;

        let dir = temp_dir("keys-perms");
        let paths = AppPaths::from_home(&dir);
        fs::create_dir_all(&paths.config_dir).unwrap();
        fs::write(&paths.keys_file, "OPENROUTER_API_KEY=secret-key-1234\n").unwrap();

        fs::set_permissions(&paths.keys_file, fs::Permissions::from_mode(0o644)).unwrap();
        let error = Keys::load(&paths).err().unwrap().to_string();
        assert!(error.contains("chmod 600"), "{error}");

        fs::set_permissions(&paths.keys_file, fs::Permissions::from_mode(0o600)).unwrap();
        let keys = Keys::load(&paths).unwrap();
        assert_eq!(keys.get("OPENROUTER_API_KEY"), Some("secret-key-1234"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn secret_values_include_file_entries() {
        let config = template();
        let keys = Keys::parse("OPENROUTER_API_KEY=secret-key-1234\n").unwrap();
        let secrets = keys.secret_values(&config);
        assert!(secrets.contains(&"secret-key-1234".to_string()));
    }
}
