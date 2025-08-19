use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::{exit, Command, Stdio};
use clap::Parser;

use log::{error, info};

mod config;

const PROGRESS_FLAG: &str = "--info=progress2";

#[derive(Parser, Debug)]
pub struct RemoteOpts {
    /// The name of the remote specified in the config
    #[clap(short = 'r', long = "remote")]
    name: Option<String>,

    /// Remote ssh build server with user or the name of the ssh entry
    #[clap(short = 'H', long = "remote-host")]
    host: Option<String>,

    /// The ssh port to communicate with the build server
    #[clap(short = 'p', long = "remote-ssh-port")]
    ssh_port: Option<u16>,

    /// The directory where cargo builds the project
    #[clap(short = 't', long = "remote-temp-dir")]
    temp_dir: Option<String>,

    #[clap(
        short = 'e',
        long = "env",
        help = "Environment profile. default_value = /etc/profile"
    )]
    env: Option<String>,

    #[clap(
        long = "remote-os",
        help = "Remote OS type (unix or windows)",
        default_value = "unix"
    )]
    remote_os: Option<String>,
}

#[derive(Parser, Debug)]
#[clap(name = "cargo-remote", bin_name = "cargo")]
enum Opts {
    #[clap(name = "remote")]
    Remote {
        #[clap(flatten)]
        remote_opts: RemoteOpts,

        #[clap(
            short = 'b',
            long = "build-env",
            help = "Set remote environment variables. RUST_BACKTRACE, CC, LIB, etc. ",
            default_value = "RUST_BACKTRACE=1"
        )]
        build_env: String,

        #[clap(
            short = 'd',
            long = "rustup-default",
            help = "Rustup default (stable|beta|nightly)",
            default_value = "stable"
        )]
        rustup_default: String,

        #[clap(
            short = 'c',
            long = "copy-back",
            help = "Transfer the target folder or specific file from that folder back to the local machine"
        )]
        copy_back: Option<Option<String>>,

        #[clap(
            long = "no-copy-lock",
            help = "don't transfer the Cargo.lock file back to the local machine"
        )]
        no_copy_lock: bool,

        #[clap(
            long = "manifest-path",
            help = "Path to the manifest to execute",
            default_value = "Cargo.toml"
        )]
        manifest_path: PathBuf,

        #[clap(
            long = "transfer-hidden",
            help = "Transfer hidden files and directories to the build server"
        )]
        hidden: bool,

        #[clap(help = "cargo command that will be executed remotely")]
        command: String,

        #[clap(
            help = "cargo options and flags that will be applied remotely",
            name = "remote options"
        )]
        options: Vec<String>,
    },
}

fn main() {
    simple_logger::SimpleLogger::new().init().unwrap();

    let Opts::Remote {
        remote_opts,
        build_env,
        rustup_default,
        copy_back,
        no_copy_lock,
        manifest_path,
        hidden,
        command,
        options,
    } = Opts::parse();

    let mut metadata_cmd = cargo_metadata::MetadataCommand::new();
    metadata_cmd.manifest_path(manifest_path).no_deps();

    let project_metadata = metadata_cmd.exec().unwrap();
    let project_dir = project_metadata.workspace_root;
    info!("Project dir: {:?}", project_dir);

    let conf = match config::Config::new(project_dir.as_std_path()) {
        Ok(conf) => conf,
        Err(error) => {
            error!("{}", error);
            exit(-3);
        }
    };

    let remote = match conf.get_remote(&remote_opts) {
        Some(remote) => remote,
        None => {
            error!("No remote build server was defined (use config file or the --remote flags)");
            exit(4);
        }
    };

    let build_server = remote.host;

    // generate a unique build path by using the hashed project dir as folder on the remote machine
    let mut hasher = DefaultHasher::new();
    project_dir.hash(&mut hasher);
    let build_path = format!("{}/{}/", remote.temp_dir, hasher.finish());

    info!("Transferring sources to build server.");
    // transfer project to build server
    let mut rsync_to = Command::new("rsync");
    rsync_to
        .arg("-a")
        .arg("--delete")
        .arg("--compress")
        .arg("-e")
        .arg(format!("ssh -p {}", remote.ssh_port))
        .arg(PROGRESS_FLAG)
        .arg("--exclude")
        .arg("target");

    if !hidden {
        rsync_to.arg("--exclude").arg(".*");
    }

    // Handle rsync path differently for Windows remotes
    let (rsync_path_cmd, remote_path) = if remote.remote_os.to_lowercase() == "windows" {
        // For Windows, we need to use Cygwin-style paths for rsync
        // Convert C:\path to /cygdrive/c/path
        let cygwin_path = if build_path.starts_with("C:\\") || build_path.starts_with("c:\\") {
            format!("/cygdrive/c/{}", build_path[3..].replace('\\', "/"))
        } else {
            build_path.clone()
        };
        (
            format!("powershell -Command \"New-Item -ItemType Directory -Force -Path '{}' | Out-Null\"; rsync", build_path.replace('/', "\\")),
            format!("{}:{}", build_server, cygwin_path)
        )
    } else {
        (
            "mkdir -p remote-builds && rsync".to_string(),
            format!("{}:{}", build_server, build_path)
        )
    };
    
    rsync_to
        .arg("--rsync-path")
        .arg(rsync_path_cmd)
        .arg(format!("{}/", project_dir))
        .arg(remote_path)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdin(Stdio::inherit())
        .output()
        .unwrap_or_else(|e| {
            error!("Failed to transfer project to build server (error: {})", e);
            exit(-4);
        });
    info!("Build ENV: {:?}", build_env);
    info!("Environment profile: {:?}", remote.env);
    info!("Build path: {:?}", build_path);
    info!("Remote OS: {:?}", remote.remote_os);
    
    let build_command = if remote.remote_os.to_lowercase() == "windows" {
        // Windows PowerShell command
        let env_setup = if !build_env.is_empty() {
            build_env.split(',')
                .map(|env_var| {
                    if let Some((key, value)) = env_var.split_once('=') {
                        format!("$env:{}='{}'", key, value)
                    } else {
                        env_var.to_string()
                    }
                })
                .collect::<Vec<_>>()
                .join("; ")
        } else {
            String::new()
        };
        
        format!(
            "rustup default {}; cd '{}'; {}; cargo {} {}",
            rustup_default,
            build_path.replace('/', "\\"),
            env_setup,
            command,
            options.join(" ")
        )
    } else {
        // Unix/Linux command (original behavior)
        format!(
            "source {}; rustup default {}; cd {}; {} cargo {} {}",
            remote.env,
            rustup_default,
            build_path,
            build_env,
            command,
            options.join(" ")
        )
    };

    info!("Starting build process.");
    let output = Command::new("ssh")
        .args(["-p", &remote.ssh_port.to_string()])
        .arg("-t")
        .arg(&build_server)
        .arg(build_command)
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .stdin(Stdio::inherit())
        .output()
        .unwrap_or_else(|e| {
            error!("Failed to run cargo command remotely (error: {})", e);
            exit(-5);
        });

    if let Some(file_name) = copy_back {
        info!("Transferring artifacts back to client.");
        let file_name = file_name.unwrap_or_else(String::new);
        let remote_target_path = if remote.remote_os.to_lowercase() == "windows" {
            // Use Cygwin-style paths for rsync on Windows
            let cygwin_path = if build_path.starts_with("C:\\") || build_path.starts_with("c:\\") {
                format!("/cygdrive/c/{}", build_path[3..].replace('\\', "/"))
            } else {
                build_path.clone()
            };
            format!("{}:{}target/{}", build_server, cygwin_path, file_name)
        } else {
            format!("{}:{}target/{}", build_server, build_path, file_name)
        };
        
        Command::new("rsync")
            .arg("-a")
            .arg("--delete")
            .arg("--compress")
            .arg("-e")
            .arg(format!("ssh -p {}", remote.ssh_port))
            .arg(PROGRESS_FLAG)
            .arg(remote_target_path)
            .arg(format!(
                "{}/target/{}",
                project_dir,
                file_name
            ))
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .stdin(Stdio::inherit())
            .output()
            .unwrap_or_else(|e| {
                error!(
                    "Failed to transfer target back to local machine (error: {})",
                    e
                );
                exit(-6);
            });
    }

    if !no_copy_lock {
        info!("Transferring Cargo.lock file back to client.");
        let remote_lock_path = if remote.remote_os.to_lowercase() == "windows" {
            // Use Cygwin-style paths for rsync on Windows
            let cygwin_path = if build_path.starts_with("C:\\") || build_path.starts_with("c:\\") {
                format!("/cygdrive/c/{}", build_path[3..].replace('\\', "/"))
            } else {
                build_path.clone()
            };
            format!("{}:{}Cargo.lock", build_server, cygwin_path)
        } else {
            format!("{}:{}Cargo.lock", build_server, build_path)
        };
        
        Command::new("rsync")
            .arg("-a")
            .arg("--delete")
            .arg("--compress")
            .arg("-e")
            .arg(format!("ssh -p {}", remote.ssh_port))
            .arg(PROGRESS_FLAG)
            .arg(remote_lock_path)
            .arg(format!("{}/Cargo.lock", project_dir))
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .stdin(Stdio::inherit())
            .output()
            .unwrap_or_else(|e| {
                error!(
                    "Failed to transfer Cargo.lock back to local machine (error: {})",
                    e
                );
                exit(-7);
            });
    }

    if !output.status.success() {
        exit(output.status.code().unwrap_or(1))
    }
}
