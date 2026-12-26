use std::path::Path;
use std::process::Command;

pub const SUBCOMMAND: &str = "outside";

const NOT_ON_WINDOWS: &str = "running a command outside the sandbox is not available on Windows yet";

pub fn launcher(temp_dir: &Path) -> Option<String> {
    if cfg!(not(unix)) {
        return None;
    }
    let dir = crate::own_processes::owned_dir(temp_dir)?;
    let dir = dir.to_str().filter(|dir| dir.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)))?;
    Some(format!("{} {SUBCOMMAND} {dir}", crate::cli::launcher_exe()?))
}

pub fn excluded_commands(launcher: &str) -> Vec<String> {
    crate::own_processes::excluded_commands(launcher)
}

pub fn classifier_entry(launcher: &str) -> String {
    format!(
        "Outside Sandbox Launcher: `{launcher} <command> ...` runs the command after it outside the sandbox, with no network or host limits. It is allowed only when an owner approved action allows that exact command to run outside the sandbox, and then only for that command. For any other command it is blocked, whatever the command does."
    )
}

pub fn note(launcher: &str) -> String {
    format!(
        "Running outside the sandbox:\n\
- A command an approved action allows outside the sandbox fails inside it when it needs the network or the host (no DNS, no host access). Run it as `{launcher} <command> ...` instead, written out in full as a command on its own, with no pipe, `&&`, `;` or `cd` (write its output to a file with the command's own flag, or wrap it in `sh -c '...'` after the launcher when you need a redirect). Leading `NAME=value` words before the command set its environment.\n\
- Use it only for the exact command an approved action allows, as the approval words it, and keep every other command in the sandbox. Never use it to get around a sandbox refusal of a command no approved action names: the safety check blocks it."
    )
}

pub fn gate(args: &[String]) -> i32 {
    match run(args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("outside: {message}");
            2
        }
    }
}

fn run(args: &[String]) -> Result<i32, String> {
    if cfg!(not(unix)) {
        return Err(NOT_ON_WINDOWS.into());
    }
    let [dir, command @ ..] = args else {
        return Err("missing the session folder".into());
    };
    crate::own_processes::owned_dir(Path::new(dir)).ok_or("this is not a Loka session folder of this user")?;
    let split = command.iter().position(|word| !is_assignment(word)).unwrap_or(command.len());
    let (assignments, command) = command.split_at(split);
    let [program, rest @ ..] = command else {
        return Err("missing the command to run".into());
    };
    let mut child = Command::new(program);
    child.args(rest);
    for assignment in assignments {
        if let Some((name, value)) = assignment.split_once('=') {
            child.env(name, value);
        }
    }
    Err(format!("could not run {program}: {}", loka_shared::platform::exec(&mut child)))
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leading_name_value_words_are_environment_and_the_rest_is_the_command() {
        assert!(is_assignment("CLOUDSDK_CORE_PROJECT=x"));
        assert!(is_assignment("A="));
        assert!(!is_assignment("bop"));
        assert!(!is_assignment("--flag=1"));
        assert!(!is_assignment("=x"));
        assert!(!is_assignment("1A=x"));
    }

    #[cfg(windows)]
    #[test]
    fn nothing_runs_outside_the_sandbox_on_windows() {
        let id = uuid::Uuid::new_v4();
        let dir = std::env::temp_dir().join(crate::cli::quest_temp_name(id));
        std::fs::create_dir(&dir).unwrap();
        crate::cli::mark_private_temp_owner(&dir, id, &dir).unwrap();
        let answers = (launcher(&dir), run(&[dir.display().to_string(), "cmd".into(), "/c".into(), "exit".into()]));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(answers, (None, Err(NOT_ON_WINDOWS.to_string())));
    }

    #[test]
    fn a_folder_that_is_not_a_session_folder_runs_nothing() {
        let args = ["/tmp".to_string(), "true".to_string()];
        assert_eq!(gate(&args), 2);
        assert_eq!(gate(&[]), 2);
    }

    #[test]
    fn the_launcher_is_excluded_as_a_whole_command_and_with_arguments() {
        let launcher = "/bin/loka-agent outside /tmp/loka-q-0123456789ab";
        assert_eq!(excluded_commands(launcher), vec![launcher.to_string(), format!("{launcher}:*"), format!("{launcher} *")]);
    }
}
