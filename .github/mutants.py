import subprocess,sys,re
A='agent/src/';P='shared/src/platform/windows.rs'
M=[
('outbox lock','bin','outbox::tests::a_lease_another',A+'remote_runner/outbox.rs','        file.try_lock().ok()?;\n',''),
('rules: refuse at start','bin','a_run_with_rules_is_refused',A+'remote_runner.rs','        bail!(crate::cmd_hub::RULES_NOT_STARTED);\n',''),
('rules: lean runs are not refused','bin','a_run_with_rules_is_refused',A+'remote_runner.rs','if !job.lean && job.command_rules.as_ref()','if job.command_rules.as_ref()'),
('rules: stop during a run','bin','rules_that_arrive_during',A+'remote_runner.rs','if config.ruled_cli.as_deref().is_some_and(|cli| crate::cmd_hub::rules_unenforced(cli, &policy))','if false'),
('rules: kill the programs too','bin','rules_that_arrive_during',A+'remote_runner.rs','                                terminate_processes(&task_pids).await;\n                                let _ = stop_tx.send(anyhow!(crate::cmd_hub::RULES_STOPPED));','                                let _ = stop_tx.send(anyhow!(crate::cmd_hub::RULES_STOPPED));'),
('rules: say why','bin','a_run_stopped_for_new_rules_says_so',A+'remote_runner.rs','Err(_) if stopped_for_rules =>','Err(_) if false && stopped_for_rules =>'),
('rules: only runs with an agent','bin','only_runs_with_an_agent',A+'remote_runner.rs','        "publish",\n    ]\n    .contains(&kind)','    ]\n    .contains(&kind)'),
('rules: only enforced CLIs','bin','a_run_is_refused_only_for_rules',A+'cmd_hub.rs',' && !policy.is_empty() && loka_shared::command_rules::enforced_for(backend)',' && !policy.is_empty() && !backend.is_empty()'),
('command hub off','bin','the_command_hub_is_off',A+'cmd_hub.rs','    cfg!(unix) && !matches!(','    !matches!('),
('command hub start refused','bin','the_command_hub_is_off',A+'cmd_hub.rs','    anyhow::ensure!(cfg!(unix), "the command hub is not available on Windows yet");\n',''),
('GitHub gate refused','bin','the_github_gate_is_off',A+'github_gate.rs','    anyhow::ensure!(cfg!(unix), "the GitHub gate is not available on Windows yet");\n',''),
('host commands refused','bin','every_command_is_refused_on_windows',A+'host_exec.rs','        return Reply::Refused { message: NOT_ON_WINDOWS.into() };\n',''),
('outside commands refused','bin','nothing_runs_outside_the_sandbox',A+'outside_sandbox.rs','        return Err(NOT_ON_WINDOWS.into());\n',''),
('browser off','bin','a_stranger_is_refused_even_when',A+'browser.rs','    cfg!(unix)\n        && std::env::var("WORLD_BROWSER")','    std::env::var("WORLD_BROWSER")'),
('browser: no trusted socket','bin','a_stranger_is_refused_even_when',A+'browser.rs','_reject_quest_temp: bool) -> bool {\n    false','_reject_quest_temp: bool) -> bool {\n    true'),
('browser: no known uid','bin','a_stranger_is_refused_even_when',A+'browser.rs','fn is_our_uid(_uid: u32) -> bool {\n    false','fn is_our_uid(_uid: u32) -> bool {\n    true'),
('relay: a stranger is refused','bin','each_quest_reaches_only',A+'remote_runner.rs','root.id.pid == pid && root.id.still_matches()','root.id.still_matches() || pid == 0'),
('hub: a stranger is refused','bin','each_quest_reaches_only',A+'mcp_hub/mod.rs','root.id.pid == current && root.id.still_matches()','root.id.still_matches()'),
('secret folder is private','shared','secret_files_get_a_private_folder',P,'    create_dir_with_private_acl(&dir)?;\n    Ok(dir)','    std::fs::create_dir_all(&dir)?;\n    Ok(dir)'),
('secret folder is swept','bin','leftover_secret_files_are_swept',A+'cli/mod.rs','std::iter::once(temp).chain(private).map','std::iter::once(temp).chain(private.filter(|_| false)).map'),
('saved key names','shared','environment::tests','shared/src/environment.rs',' || crate::platform::RESERVED_ENV.contains(&name)',''),
('child home is a full path','shared','a_childs_home_counts_only',P,'Some(PathBuf::from(value)).filter(|home| home.is_absolute())','Some(PathBuf::from(value))'),
('own home is home_dir','program','nothing_starts_without_a_home',A+'main.rs','    loka_shared::platform::check_home()?;\n',''),
('Claude home is a full path','bin','a_home_that_is_no_full_path',A+'claude/mod.rs','and_then(|home| loka_shared::platform::child_home(home.into())).map(|home| home.join(".claude"))','map(|home| PathBuf::from(home).join(".claude"))'),
('folder owner is checked','shared','a_junction_or_a_folder_of_another_owner',P,'owner == us || (elevated && owner == ADMINISTRATORS)','owner == us || elevated || owner == ADMINISTRATORS'),
('folder is no link','shared','a_junction_or_a_folder_of_another_owner',P,'Ok::<bool, std::io::Error>(found.is_dir() && !found.file_type().is_symlink() && ours)','Ok::<bool, std::io::Error>((found.is_dir() || found.file_type().is_symlink()) && ours)'),
('private owner file refused','shared','a_private_owner_file_is_only',P,'pub fn is_private_owner_file(_meta: &std::fs::Metadata) -> bool {\n    false','pub fn is_private_owner_file(_meta: &std::fs::Metadata) -> bool {\n    true'),
('own tool server is kept','bin','an_interrupt_keeps_lokas_own',A+'codex/app_server.rs',', "loka-agent.exe\\" mcp"]',']'),
('Ctrl+Break is heard','program','ctrl_break_stops',P,'            _ = self.ctrl_break.recv() => "Ctrl+Break",\n',''),
('AGENTS.md stays out of commits','bin','agents_md_is_the_same_file',A+'git/workspace.rs','        tokio::fs::write(&exclude, format!("{hidden}{separator}{AGENTS_MD_HIDDEN}\\n")).await?;\n','        let _ = separator;\n'),
('AGENTS.md is made again','bin','a_link_left_behind',A+'git/workspace.rs','            tokio::fs::remove_file(&agents_md).await?;\n','            return Ok(());\n'),
('a foreign AGENTS.md is kept','bin','an_agents_md_that_is_not_our_link',A+'git/workspace.rs',' || !git_holds(repo_path, "AGENTS.md").await?',''),
('a foreign AGENTS.md is kept, no mark','bin','an_agents_md_that_is_not_our_link',A+'git/workspace.rs','if !ours || !found.is_file()','if !found.is_file()'),
]
CMD={'bin':['-p','loka-agent','--bin','loka-agent'],'shared':['-p','loka-shared','--lib'],'program':['-p','loka-agent','--test','runner_program']}
def main(shard,of):
    bad=0
    for i,(name,kind,test,f,old,new) in enumerate(M):
        if i%of!=shard: continue
        src=open(f,'rb').read(); n=src.count(old.encode())
        if n!=1: print(f'NOT APPLIED {name}: found {n} times'); bad=1; continue
        open(f,'wb').write(src.replace(old.encode(),new.encode()))
        try: r=subprocess.run(['cargo','test',*CMD[kind],'--locked',test],capture_output=True,timeout=900); out=(r.stdout+r.stderr).decode(errors='replace')
        finally: open(f,'wb').write(src)
        failed=sorted(set(re.findall(r'(?m)^test (\S+) \.\.\. FAILED',out)))
        ran=re.findall(r'(?m)^test result: \w+\. .* failed',out)
        if not ran: print(f'NO RESULT {name}\n'+'\n'.join(l for l in out.splitlines() if l.startswith('error'))[:600]); bad=1
        elif r.returncode and failed: print(f'caught  {name}  <- '+', '.join(failed))
        else: print(f'MISSED {name}: exit {r.returncode}, {ran[-1]}'); bad=1
        sys.stdout.flush()
    sys.exit(bad)
if sys.argv[1]=='check':
    for m in M:
        n=open(m[3],'rb').read().decode().count(m[4])
        if n!=1: print(m[0],n)
else: main(int(sys.argv[1]),int(sys.argv[2]))
