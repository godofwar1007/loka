use super::tests::{api_answering, manual_keeper, quest_job};
use super::*;

#[test]
#[ignore]
fn every_quest_cli_starts_inside_its_quest_windows_job_helper() {
    std::env::set_var("WORLD_TASK_SANDBOX", "off");
    std::env::set_var("WORLD_ENABLE_OPENCODE", "1");
    if let Some(temp) = std::env::var_os("EVERY_CLI_TEMP_ROOT") {
        std::env::set_var("LOKA_PRIVATE_TEMP_ROOT", temp);
    }
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
    runtime.block_on(async {
        let root = std::env::temp_dir().join(format!("loka-every-cli-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(root.join("workspaces")).unwrap();
        std::fs::create_dir_all(root.join("skills")).unwrap();
        std::fs::create_dir_all(root.join("uploads")).unwrap();
        let (api, answering) = api_answering(json!({ "steers": [] }).to_string()).await;
        let outbox = Outbox::open(&root, Arc::new(api.clone())).unwrap();

        let other_quest = Uuid::new_v4();
        let _other_active = workspaces::activate(&root, Uuid::new_v4(), &format!("tasks/{other_quest}/world"));
        let mut seed_cmd = tokio::process::Command::new("cmd.exe");
        seed_cmd
            .args(["/d", "/c", "exit 0"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut seed_child = crate::quest_storage::scope_job(Some(other_quest), async move {
            crate::cli::spawn_in_job(&mut seed_cmd)
        })
        .await
        .unwrap();
        let _ = seed_child.wait().await;

        let backends = [
            ("claude", "claude-sonnet-4-5", ("ANTHROPIC_API_KEY", "sk-ant-test")),
            ("codex", "gpt-5.4", ("OPENAI_API_KEY", "sk-test")),
            ("cursor", "sonnet-4.5", ("CURSOR_API_KEY", "cur-test")),
            ("opencode", "fake/model", ("OPENAI_API_KEY", "sk-test")),
            ("omp", "anthropic/claude-sonnet-4-5", ("ANTHROPIC_API_KEY", "sk-ant-test")),
        ];

        for (backend, model, (env_key, env_val)) in backends {
            let quest_id = Uuid::new_v4();
            let workspace_key = format!("tasks/{quest_id}/world");
            let workspace = root.join("workspaces").join("tasks").join(quest_id.to_string()).join("world");
            std::fs::create_dir_all(&workspace).unwrap();
            let pid_file = workspace.join("pid.txt");
            let release_file = workspace.join("release.txt");

            let mut job = quest_job("task");
            job.task_id = Some(quest_id);
            job.cli = backend.to_string();
            job.model = model.to_string();
            job.workspace.key = workspace_key.clone();
            job.environment.insert(env_key.to_string(), env_val.to_string());

            let pids: SpawnedPids = Arc::new(Mutex::new(Vec::new()));
            let (keeper, _stop_tx, _timeout_tx) = manual_keeper(pids.clone());
            let progress = Arc::new(Mutex::new(RunProgress::new(
                workspace_key,
                None,
                Redactor::new(std::iter::empty::<String>()),
                pids,
            )));
            let events = outbox.lane(job.lease_id).sink();
            let run_api = api.clone();
            let run_root = root.clone();
            let run_task = tokio::spawn(async move {
                execute_job(&run_api, &run_root, job, None, &Pool::new(0), keeper, events, Arc::default(), progress).await
            });

            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            let mut cli_pid = None;
            while tokio::time::Instant::now() < deadline {
                if let Ok(text) = std::fs::read_to_string(&pid_file) {
                    if let Ok(pid) = text.trim().parse::<u32>() {
                        if pid > 0 {
                            cli_pid = Some(pid);
                            break;
                        }
                    }
                }
                if run_task.is_finished() {
                    let early = run_task.await;
                    panic!("{backend}: execute_job exited before writing pid.txt: {early:?}");
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            let cli_pid = cli_pid.unwrap_or_else(|| panic!("{backend}: fake CLI did not write pid.txt"));
            let in_quest_job = crate::quest_storage::quest_job_contains_pid(quest_id, cli_pid);
            let in_runner_job = crate::quest_storage::runner_job_contains_pid(cli_pid);
            let in_other_job = crate::quest_storage::quest_job_contains_pid(other_quest, cli_pid);

            let _ = std::fs::write(&release_file, "go");
            let finished = tokio::time::timeout(Duration::from_secs(20), run_task)
                .await
                .unwrap_or_else(|_| panic!("{backend}: execute_job did not finish after release"))
                .unwrap();

            assert!(in_quest_job, "{backend} pid {cli_pid} was not in its quest Windows job (result={finished:?})");
            assert!(in_runner_job, "{backend} pid {cli_pid} was not in the runner Windows job");
            assert!(!in_other_job, "{backend} pid {cli_pid} must not belong to another quest's Windows job");
            let completion = finished.unwrap_or_else(|e| panic!("{backend} execute_job error: {e:#}"));
            assert_eq!(completion.exit_code, 0, "{backend} non-zero completion: {completion:?}");
        }

        let fork_quest_id = Uuid::new_v4();
        let fork_key = format!("tasks/{fork_quest_id}/world");
        let fork_workspace = root.join("workspaces").join("tasks").join(fork_quest_id.to_string()).join("world");
        std::fs::create_dir_all(&fork_workspace).unwrap();
        let mut fork_job = quest_job("task");
        fork_job.task_id = Some(fork_quest_id);
        fork_job.cli = "opencode".to_string();
        fork_job.model = "fake/model".to_string();
        fork_job.workspace.key = fork_key.clone();
        fork_job.cli_session_id = Some("o1".to_string());
        fork_job.resume = true;
        fork_job.fork = true;
        fork_job.environment.insert("OPENAI_API_KEY".to_string(), "sk-test".to_string());

        let fork_pids: SpawnedPids = Arc::new(Mutex::new(Vec::new()));
        let (fork_keeper, _fork_stop, _fork_timeout) = manual_keeper(fork_pids.clone());
        let fork_progress = Arc::new(Mutex::new(RunProgress::new(
            fork_key,
            None,
            Redactor::new(std::iter::empty::<String>()),
            fork_pids,
        )));
        let fork_events = outbox.lane(fork_job.lease_id).sink();
        let fork_api = api.clone();
        let fork_root = root.clone();
        let fork_task = tokio::spawn(async move {
            execute_job(&fork_api, &fork_root, fork_job, None, &Pool::new(0), fork_keeper, fork_events, Arc::default(), fork_progress).await
        });

        for (stage, pid_name, release_name) in [
            ("opencode export", "export.pid", "export.go"),
            ("opencode import", "import.pid", "import.go"),
            ("opencode run", "pid.txt", "release.txt"),
        ] {
            let pid_path = fork_workspace.join(pid_name);
            let go_path = fork_workspace.join(release_name);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            let mut stage_pid = None;
            while tokio::time::Instant::now() < deadline {
                if let Ok(text) = std::fs::read_to_string(&pid_path) {
                    if let Ok(pid) = text.trim().parse::<u32>() {
                        if pid > 0 {
                            stage_pid = Some(pid);
                            break;
                        }
                    }
                }
                if fork_task.is_finished() {
                    let early = fork_task.await;
                    panic!("{stage}: execute_job exited before writing {pid_name}: {early:?}");
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            let stage_pid = stage_pid.unwrap_or_else(|| panic!("{stage}: fake CLI did not write {pid_name}"));
            let in_quest_job = crate::quest_storage::quest_job_contains_pid(fork_quest_id, stage_pid);
            let in_runner_job = crate::quest_storage::runner_job_contains_pid(stage_pid);
            let in_other_job = crate::quest_storage::quest_job_contains_pid(other_quest, stage_pid);
            let _ = std::fs::write(&go_path, "go");
            assert!(in_quest_job, "{stage} pid {stage_pid} was not in its quest Windows job");
            assert!(in_runner_job, "{stage} pid {stage_pid} was not in the runner Windows job");
            assert!(!in_other_job, "{stage} pid {stage_pid} must not belong to another quest's Windows job");
        }
        let fork_finished = tokio::time::timeout(Duration::from_secs(20), fork_task)
            .await
            .expect("opencode fork did not finish after release")
            .unwrap();
        let fork_completion = fork_finished.unwrap_or_else(|e| panic!("opencode fork execute_job error: {e:#}"));
        assert_eq!(fork_completion.exit_code, 0, "opencode fork non-zero completion: {fork_completion:?}");

        drop(_other_active);
        answering.abort();
        drop(outbox);
        let _ = std::fs::remove_dir_all(&root);
    });
}

#[test]
fn every_quest_cli_starts_inside_its_quest_windows_job() {
    use std::os::windows::process::CommandExt;

    let dir = std::env::temp_dir().join(format!("loka-every-cli-bin-{}", Uuid::new_v4().simple()));
    let bin_dir = dir.join("bin");
    let temp_dir = dir.join("temp");
    std::fs::create_dir_all(&bin_dir).unwrap();
    std::fs::create_dir_all(&temp_dir).unwrap();

    let template = bin_dir.join("claude.exe");
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests").join("programs").join("every_cli.rs");
    let built = std::process::Command::new("rustc").args(["--edition", "2021", "-o"]).args([&template, &source]).output().unwrap();
    assert!(built.status.success(), "{}", String::from_utf8_lossy(&built.stderr));
    for name in ["codex.exe", "cursor-agent.exe", "opencode.exe", "omp.exe"] {
        std::fs::copy(&template, bin_dir.join(name)).unwrap();
    }

    let joined_path = std::env::join_paths(
        std::iter::once(bin_dir.clone()).chain(
            std::env::var_os("PATH")
                .map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
                .unwrap_or_default(),
        ),
    )
    .unwrap();

    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "remote_runner::every_cli_tests::every_quest_cli_starts_inside_its_quest_windows_job_helper",
            "--ignored",
            "--nocapture",
        ])
        .env("PATH", joined_path)
        .env("EVERY_CLI_TEMP_ROOT", &temp_dir)
        .creation_flags(0x0800_0000)
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
