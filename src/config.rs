use serde::Deserialize;
use directories::ProjectDirs;

#[derive(Debug, Clone)]
pub struct Remote {
    pub name: String,
    pub host: String,
    pub ssh_port: u16,
    pub temp_dir: String,
    pub env: String,
    pub remote_os: String,
}

#[derive(Debug, Deserialize)]
struct PartialRemote {
    pub name: Option<String>,
    pub host: String,
    pub ssh_port: Option<u16>,
    pub temp_dir: Option<String>,
    pub env: Option<String>,
    pub remote_os: Option<String>,
}

impl Default for Remote {
    fn default() -> Self {
        Self {
            name: String::new(),
            host: String::new(),
            ssh_port: 22,
            temp_dir: "~/remote-builds".to_string(),
            env: "/etc/profile".to_string(),
            remote_os: "unix".to_string(),
        }
    }
}

impl From<PartialRemote> for Remote {
    fn from(minimal_remote: PartialRemote) -> Self {
        let default = Remote::default();
        let name = minimal_remote.name.unwrap_or(default.name);
        let ssh_port = minimal_remote.ssh_port.unwrap_or(default.ssh_port);
        let temp_dir = minimal_remote.temp_dir.unwrap_or(default.temp_dir);
        let env = minimal_remote.env.unwrap_or(default.env);
        let remote_os = minimal_remote.remote_os.unwrap_or(default.remote_os);
        Remote {
            name,
            host: minimal_remote.host,
            ssh_port,
            temp_dir,
            env,
            remote_os,
        }
    }
}

impl<'de> Deserialize<'de> for Remote {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        PartialRemote::deserialize(deserializer).map(Self::from)
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct Config {
    #[serde(rename = "remote")]
    remotes: Option<Vec<Remote>>,
}

impl Config {
    pub fn new(project_dir: &std::path::Path) -> Result<Self, config::ConfigError> {
        let mut conf = config::Config::builder();

        if let Some(proj_dirs) = ProjectDirs::from("", "", "cargo-remote") {
            let config_file = proj_dirs.config_dir().join("cargo-remote.toml");
            if config_file.is_file() {
                conf = conf.add_source(config::File::from(config_file));
            }
        }

        let project_config = project_dir.join(".cargo-remote.toml");
        if project_config.is_file() {
            conf = conf.add_source(config::File::from(project_config));
        }

        conf.build()?.try_deserialize()
    }

    pub fn get_remote(&self, opts: &crate::RemoteOpts) -> Option<Remote> {
        let remotes = self.remotes.clone().unwrap_or_default();
        let config_remote = match &opts.name {
            Some(remote_name) => remotes
                .into_iter()
                .find(|remote| remote.name == *remote_name),
            None => remotes.into_iter().next(),
        };

        let blueprint_remote = match (config_remote, opts.host.is_some()) {
            (Some(config_remote), _) => config_remote,
            (None, true) => Remote::default(),
            (None, false) => return None,
        };

        Some(Remote {
            name: opts.name.clone().unwrap_or_else(|| blueprint_remote.name.clone()),
            host: opts.host.clone().unwrap_or_else(|| blueprint_remote.host.clone()),
            ssh_port: opts.ssh_port.unwrap_or(blueprint_remote.ssh_port),
            temp_dir: opts.temp_dir.clone().unwrap_or_else(|| blueprint_remote.temp_dir.clone()),
            env: opts.env.clone().unwrap_or_else(|| blueprint_remote.env.clone()),
            remote_os: opts.remote_os.clone().unwrap_or_else(|| blueprint_remote.remote_os.clone()),
        })
    }
}
