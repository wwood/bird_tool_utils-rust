use std;
use std::io::Read;
use version_compare::Version;
use which::which;

/// Check whether a command is available at all using the which crate
pub fn check_for_external_command_presence_with_which(executable_name: &str) -> Result<(), String> {
    debug!("Checking for {} ..", executable_name);
    match which(executable_name) {
        Ok(_) => {
            debug!("Found {}", executable_name);
            Ok(())
        }
        Err(_) => {
            error!(
                "Could not find an available {} executable.",
                executable_name
            );
            let error_string = format!(
                "Cannot continue without {}. Please install it and ensure it is in your PATH",
                executable_name
            );
            error!("{}", error_string);
            Err(error_string)
        }
    }
}

/// Check whether a command is available at all
pub fn check_for_external_command_presence(
    executable_name: &str,
    testing_cmd: &str,
) -> Result<(), String> {
    debug!("Checking for {} ..", executable_name);
    let mut cmd = std::process::Command::new("bash");
    cmd.arg("-c")
        .arg(testing_cmd)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut process = cmd.spawn().expect("Unable to execute bash");
    let es = process.wait().unwrap_or_else(|_| {
        panic!(
            "Failed to glean exitstatus while checking for presence of {}",
            executable_name
        )
    });
    if es.success() {
        Ok(())
    } else {
        error!(
            "Could not find an available {} executable.",
            executable_name
        );
        let mut err = String::new();
        process
            .stderr
            .expect("Failed to grab stderr from failed executable finding process")
            .read_to_string(&mut err)
            .expect("Failed to read stderr into string");
        error!("The STDERR was: {:?}", err);
        let error_string = format!(
            "Cannot continue without {}. Testing for presence with `{}` failed",
            executable_name, testing_cmd
        );
        error!("{}", error_string);
        Err(error_string)
    }
}

/// Check whether a program has a sufficient version. The method of doing this
/// differs between programs - here the --version flag is assumed to work (see
/// code for more details).
pub fn default_version_check(
    executable_name: &str,
    min_version: &str,
    allow_nonzero_exitstatus: bool,
    command: Option<&str>,
) -> Result<(), String> {
    let version_command = match command {
        Some(cmd) => cmd.to_string(),
        None => format!("{} --version 2>&1", executable_name),
    };
    let mut cmd = std::process::Command::new("bash");
    cmd.arg("-c")
        .arg(&version_command)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut process = cmd.spawn().expect("Unable to execute bash");
    let es = process.wait().unwrap_or_else(|_| {
        panic!(
            "Failed to glean exitstatus while checking for presence of {}",
            executable_name
        )
    });
    if !allow_nonzero_exitstatus && !es.success() {
        error!(
            "Could not find an available {} executable.",
            executable_name
        );
        let mut err = String::new();
        process
            .stderr
            .expect("Failed to grab stderr from failed executable finding process")
            .read_to_string(&mut err)
            .expect("Failed to read stderr into string");
        error!("The STDERR was: {:?}", err);
        let error_string = format!(
            "Cannot continue without {}. Finding version of `{}` failed",
            executable_name, &version_command
        );
        error!("{}", error_string);
        return Err(error_string);
    }
    let mut version = String::new();
    process
        .stdout
        .expect("Failed to grab stdout from failed command version finding process")
        .read_to_string(&mut version)
        .expect("Failed to read stdout into string");
    // Split the version string on newlines, and take the first line, and take the last word
    let first_line = version
        .lines()
        .next()
        .unwrap_or_else(|| panic!("Unable to parse version for {} (error 1)", &executable_name));
    let last = first_line
        .split_whitespace()
        .last()
        .unwrap_or_else(|| panic!("Unable to parse version for {} (error 2)", &executable_name));
    version = last.to_string();
    debug!(
        "Running {}, found version STDOUT: {:?}",
        executable_name, version
    );
    if version.starts_with("v") {
        debug!("Removed leading v from version string");
        version = version[1..].to_string();
    }

    let expected_version = Version::from(min_version)
        .expect("Programming error: failed to parse code-specified version");
    let found_version = Version::from(
        version
            .lines()
            .next()
            .unwrap_or_else(|| panic!("Unable to parse version for {} (error 1)", &executable_name))
            .trim()
            .rsplit(' ')
            .next()
            .unwrap_or_else(|| {
                panic!("Unable to parse version for {} (error 2)", &executable_name)
            }),
    )
    .unwrap_or_else(|| {
        panic!(
            "Unable to parse version number '{}' from executable {}",
            version, executable_name
        )
    });

    info!("Found {} version {} ", executable_name, found_version);
    if found_version < expected_version {
        Err(format!(
            "It appears the available version of {} is too old \
                (found version {}, required is {})",
            executable_name, found_version, expected_version
        ))
    } else {
        Ok(())
    }
}
