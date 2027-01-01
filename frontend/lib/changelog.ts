export type ChangelogEntry = {
  date: string;
  title: string;
  items: string[];
};

export const CHANGELOG: ChangelogEntry[] = [
  {
    date: "2026-12-25",
    title: "Stop a reply and queue the next message",
    items: [
      "**Stop button in the message box**: while your agent is answering, Send turns into a red Stop. Press it or Esc and the agent stops right away, in chats and quick chats.",
      "**Nothing is lost when you stop**: what the agent already wrote stays in the chat, with Retry under it.",
      "**Queue your next message**: type while your agent answers and it goes next, or press Send now to stop the reply and go first. Queued messages can be sent now, edited or removed.",
      "The chat no longer repeats itself while an agent works: one line says what it is doing, and how long it thought stays on the finished reply.",
      "**See how a reply ended at a glance**: the dot pattern beside a reply changes shape and color when it finishes, is stopped, hits a limit, loses its connection or needs you to sign in, with what to do next in plain words.",
      "Open the reasoning to see which steps are done, running, stopped or failed, and how many files it mentions.",
      "When the disk is almost full, the files of a failed task without a repository are kept, like unsaved changes in a repository.",
    ],
  },
  {
    date: "2026-12-23",
    title: "Allowed commands run again on Claude Code 2.1.355",
    items: [
      "Commands you allow to run on your Mac work again in tasks that use Claude Code 2.1.355. If a newer Claude Code changes how it starts commands, the refusal now says so instead of asking for a plain command.",
    ],
  },
  {
    date: "2026-12-23",
    title: "Calmer messages between agents",
    items: [
      "Messages between agents show as plain From and To lines again, and long exchanges fold behind one line that shows who was talking.",
    ],
  },
  {
    date: "2026-12-23",
    title: "Long conversations stay quick",
    items: [
      "**Shorter waits in long conversations**: when a long chat is compacted, your agent keeps a short summary of open work, decisions and links instead of one that grows every time. If the summary still gets too long, the agent saves its notes and starts fresh by itself.",
    ],
  },
  {
    date: "2026-12-22",
    title: "Terminal tab fixes",
    items: [
      "Closing the Terminal tab while shells are running asks whether to minimize or close them all, and the terminal chip in an agent's message box goes away when you switch to another tab.",
    ],
  },
  {
    date: "2026-12-22",
    title: "Stacked chat receipts and quieter routine task completions",
    items: [
      "**Stacked receipts with automatic folding**: consecutive finished tasks, settled approvals, drafts and rules stack into one compact group, folding older items behind an expandable earlier-updates row once four or more build up while keeping open questions and active tasks always visible.",
      "**Quieter routine task completions**: when a task finishes or merges cleanly and its card already shows the summary and pull request with no next step or report to highlight, your agent stays quiet instead of repeating the card in prose.",
    ],
  },
  {
    date: "2026-12-22",
    title: "Live stateful action cards and task stage rail in main conversation",
    items: [
      "**Live action cards for approvals, drafts, plans, and questions**: action cards update in place as they run, show each step, offer inline Retry when a step fails, use press-and-hold confirmation for high-risk sends and broad permissions, and fold into a one-line expandable receipt once settled.",
      "**Unified replies and in-place revisions**: explanations stay attached to the drafts or questions they introduce in one card, and revised drafts or questions update the open card in place instead of leaving stale cards behind.",
      "**Live stage rail on active task cards**: expanded task cards show progress from planning through build milestones, review, publishing, and pull request, with an inline Retry button when a task stops on an error.",
    ],
  },
  {
    date: "2026-12-22",
    title: "Cleaner main conversation with one live task card per task",
    items: [
      "**One live task card per task**: each task updates a single card in your main conversation across starts, follow-ups, reviews, and merges instead of posting duplicate cards, while the task room keeps the full round-by-round history.",
      "**One-line receipts for finished tasks**: completed and merged tasks fold down to a calm single-line row that expands to show the summary, pull request, and earlier rounds, and task mentions stay inline when the card is already in view.",
    ],
  },
  {
    date: "2026-12-22",
    title: "Optional task verification checks and formal verification skill",
    items: [
      "**Optional verification checks on any task**: attach a deterministic check command to any task so Loka runs it independently after work finishes, blocks shipping if it fails, hands the result to the independent reviewer, and shows expandable output in the task room.",
      "**Built-in Formal verification skill**: install Formal verification from Tools and skills or Cmd K when working on risky state machines, permissions, concurrency, or parsers to check invariants and audit specs.",
    ],
  },
  {
    date: "2026-12-22",
    title: "Leaner prompts and minimal permissions for new agents",
    items: [
      "**Minimal default permissions**: new agents start with admin permissions turned off, so you can enable only what each agent needs in its Settings. Existing agents keep their current permissions.",
      "**Focused rules and approvals**: agents only receive rules and approved actions that match their agent, team, and repository, cutting redundant prompt text.",
    ],
  },
  {
    date: "2026-12-21",
    title: "Steadier browser on Mac",
    items: ["The browser on Mac keeps your page open when you switch to another tab and back, and its address bar shows the web address cleanly."],
  },
  {
    date: "2026-12-17",
    title: "Remote T3 Code servers over Tailscale",
    items: [
      "**Remote T3 Code servers**: pair remote devboxes running T3 Code over Tailscale through your Mac from Settings > Devices, with macOS Keychain credentials, remote folder browsing and git diffs, live approvals and questions in chat, and one-click connect cards.",
    ],
  },
  {
    date: "2026-12-16",
    title: "Loka Marketplace, Eval and Hillclimb, and a lighter Mac app",
    items: [
      "**Loka Marketplace**: browse official Loka tools and skills in one place, with clear safety labels and one-click preview and install.",
      "**Share skills**: share any standalone skill as an unlisted link or setup file, just like agents and teams.",
      "**Built-in Eval & Hillclimb skill**: install Eval & Hillclimb from Tools and skills or Cmd K to build real-data binary evals with two sign-off gates, 5-pass baseline noise measurement, and autonomous hillclimbing across Claude, omp, Codex, Cursor, and OpenCode.",
      "**Overfit and noise guardrails in Persistent Reasoning**: checkpoints can track train score, held-out test score, noise band, and quality floor, flagging overfit, within-noise, and below-floor rounds in the Reasoning Ledger so noisy edits revert cleanly.",
      "Lower CPU, memory, and battery usage on Mac: animations, maps, and checks pause whenever Loka is covered by another window, unused browser tabs and caches free memory automatically, and your Mac sleeps normally when no task is running.",
      "**Edit drafts in place**: double click a drafted reply to edit it right where it sits, with the word you clicked already selected. Press Escape or Cmd Enter when you are done.",
      "**Compact task cards**: task cards in chat show a short preview of the goal and link to the task room, where the full brief lives, and to the task folder.",
      "Pictures and videos you send appear in chat right away without loading again, work in a task room shows after the task starts instead of above it, and message actions like Copy and Reply no longer get cut off.",
    ],
  },
  {
    date: "2026-12-15",
    title: "Questions above the message box and smoother jumps in chat",
    items: [
      "**Questions above the message box**: your agent's open questions wait in one card where you type. Step through them with Option Shift Up and Down, pick an option with 1 to 9 or type your own answer, and a picked option shows as You chose on the question instead of a separate reply.",
      "Option buttons on agent cards, like a side by side comparison, wait in the same question card above the message box.",
      "With several open questions, pick an answer for each and send them all at once with Send answers.",
      "On shorter windows the left sidebar folds the views that do not fit into a More menu, so nothing needs scrolling. Terminal tabs start on their own when you open them, and the terminal chip in the message box only shows while a terminal is on screen.",
      "Suggested next steps sit above the message box, jumping to a message glides there and lands with it in view, Jump to latest no longer stops short, and the thinking line keeps one running timer from your message to the answer.",
      "Code in chat shows its language and syntax colors with Copy, Wrap and Run in one header, and long blocks fold. Drafted review comments sit in one card you can send together, and Cmd K results stay on one line and start at the top as you type.",
      "Agents can propose as many standing rules in chat as needed without hitting an open-suggestion limit, and open Save as rule cards stack cleanly until you save or dismiss each one.",
    ],
  },
  {
    date: "2026-12-15",
    title: "Shared setups, a terminal font picker, Cmd W closes tabs, and a new welcome guide",
    items: [
      "**Shared agent and team setups**: share any agent or team as an unlisted link that opens on any device, open shared links straight in the Loka Mac app, or paste a link or import a setup file in Settings > Shared setups or Cmd K.",
      "**Terminal font**: choose an installed monospace font in Settings > Terminal. The change applies across the Terminal tab, Folders and workspaces while your shells keep running.",
      "**Cmd W closes the tab in front**: it closes the focused tab or split instead of hiding the whole window, and falls back to closing the window only when no tab can close.",
      "**A new Welcome to Loka guide**: the welcome page in Pages shows how Loka works in three steps and has cards that open each part of the app. Home puts it first in Getting started, which counts setup as your first step and adds building your team.",
      "**Per-agent reasoning effort**: pick a default when creating or editing an agent. Each agent shows only the levels its coding tool and model support, shows its default in chat, and you can still change effort per message.",
      "Select command output in chat to copy or quote it, right-click any picture to copy or save it, headers fold to icons in narrow splits, agent cards show a Message button, and the town loads only when you explore it.",
      "**Cleaner notifications and chat badges**: unread counts combine agent and channel messages, reading or replying clears notifications in every open tab, Home lists each question once, and you can clear open questions older than 7 days in one click.",
      "Settings > Factory reset wipes the workspace to start fresh, condition waits and scripts finish without stuck runs, resumed quick tasks skip extra review pauses, Mac sandboxes run heredocs and git fetches cleanly, and finishing a to-do in chat closes its popup.",
    ],
  },
  {
    date: "2026-12-14",
    title: "Connect your tools during setup, a welcome guide and help one click away",
    items: [
      "**Connect your tools during setup**: first-time setup offers GitHub, Slack, Linear, Notion, Gmail and Google Calendar in one step, each with a line on what it unlocks, and you can skip it and connect later.",
      "**Welcome to Loka page**: setup writes a short guide into your Pages that you can ask your agent about, and a Getting started checklist on Home ticks itself off as you read it, connect a tool, hand off a task, set a schedule and more.",
      "**Help at the bottom of the sidebar**: keyboard shortcuts, the newest changes and app updates in one menu, with a count when something is new.",
      "**Cmd K knows what is open**: with a page, task or agent chat in front, Cmd K shows it at the top so you can ask about it in one line, or press Backspace to search everything.",
      "**New portraits and dark palettes**: Risograph-style portraits, an avatar picker you roll like a wall of characters in setup and Settings, and Classic, Deep Ink, Espresso or Pine for dark mode.",
      "Link previews show richer cards for more sites and connected tools, chat navigation is steadier, and browser tabs name the screen you are on, like Pages › Welcome to Loka.",
      "Tasks on your Mac sign and publish commits cleanly with commit signing on, run approved commands that open web links, see Xcode and Metal tools in the sandbox, run condition waits and scripts inside the task folder, and publish without waiting behind other running tasks.",
      "Connected tools work across chats and tasks, long Gemini sessions compact before they stall, Vertex Gemini keeps valid thinking levels across tool calls, and you can set an agent's default thinking effort.",
    ],
  },
  {
    date: "2026-12-12",
    title: "Persistent reasoning, needs-you anchors, a tool catalog and plain names",
    items: [
      "**Plain names across Loka**: everyday words everywhere (Tasks, Pages, Folders, Learn, Swarm, Tools and skills, Permissions), and the old names still match in search.",
      "**Persistent reasoning for any model**: give a hard task up to 24 hours, follow its hypotheses, ruled-out paths and verified attempts in the Reasoning Ledger, extend its deadline, or switch models between turns without losing what it learned.",
      "**Needs-you anchors and tags**: messages waiting for your answer, decision or approval show as tagged ticks along the chat and under Needs you on Home, so you can filter by your own tags, jump to one, reply or dismiss it, or dismiss all of an agent's at once.",
      "**Tool and skill catalog**: install popular tools and skills like Linear, Notion, Sentry, Figma, Postgres and Playwright in one click from Tools and skills or Cmd K, and agents can drop install cards right in chat.",
      "**Tasks that wait for free**: a task can pause while a build, deploy or check finishes and pick up on its own when it is ready, with no AI spent while it waits, and agents can list everything they are waiting on in one place.",
      "Task rooms show collaborators, milestones, changes, outputs and sessions together, workspaces can hold live web pages, quotes land in the chat you already have open, and rules can carry a domain so agents load only the ones that fit the work.",
      "Switching views opens instantly, long chats and live replies stay smooth with far less CPU and graphics memory, and jumping to an old message opens a centered view with Jump to latest.",
      "Tasks save their progress and resume after the runner restarts, a problem in one task no longer stops the others, quick tasks always tell their agent when they finish, files you attach to a quick chat reach the agent, and GitHub works the same in every coding tool.",
    ],
  },
  {
    date: "2026-12-10",
    title: "One-click connections, schedules that check first, and quieter watches",
    items: [
      "**One-click connections**: connect Linear, Notion, Gmail and Google Calendar from chat or Settings, so agents can check your calendar, search mail, draft replies and work with your issues and docs.",
      "**Schedules that check before waking AI**: a schedule can run a script, a web request or a tool on your Mac and wake your agent only when the result matches, so quiet checks cost nothing.",
      "**Watches and feeds that wake only for what matters**: give one a condition, like only failed CI, and every other event costs no AI turn.",
      "**New task on the quest board**: hand work straight to an agent with an optional handoff note.",
      "Agents can offer to save a rule or suggest a next step as a card you accept in one click, and Home has a Teach me card with features to try next.",
      "Search forgives typos, quick chats let you pick the tool, model and thinking effort, and you can open any agent in a terminal from its chat.",
      "Your Google login stays hidden from quest tools while omp agents keep using Vertex models, and long tool results no longer flood an agent's memory.",
      "Follow-up messages merge instead of piling up waiting quests, stopping a stuck run frees the next one right away, and videos show a real first frame. Commands you allow on your Mac work again in quests on a recent Claude Code. Minor fixes for speed, the Mac app and terminals.",
    ],
  },
  {
    date: "2026-11-29",
    title: "A guided start, quests that find their repo, and rules that apply right away",
    items: [
      "**A quicker start**: a short guided setup where you pick your name and a look or photo, check your coding tools, then hand over your first quest.",
      "**Quests pick up the right GitHub repository**: when a task mentions a connected repository, Loka attaches it on its own, and a quest started without one can attach one mid-run.",
      "**New permissions apply without starting over**: allowing a command or widening a rule takes effect right away on running quests and follow-ups.",
      "**More reliable agent browsing**: agents keep reaching their browser after a quest resumes, handle page pop-ups without freezing and recover when a sign-in page stalls, and Cursor quests follow your allow rules and website permissions.",
      "**Preview anything in Workshop**: pictures, vector art, 3D models, audio, video and documents open cleanly in Workshop tabs.",
      "Chats show thinking on your agent's latest reply, with a switch in Settings > Appearance to keep it on every reply.",
      "Pressing Run on a command block runs it in the shell named on the block (fish, bash, zsh or sh), or your login shell when none is named.",
      "To-dos open over your current view instead of switching to Lists. Minor fixes for reviews, omp quests and dragging cards on boards.",
    ],
  },
  {
    date: "2026-11-28",
    title: "A new Home, live thinking and rules for the right agents",
    items: [
      "**A new Home**: one box to tell your agents what to do next, with starters like Catch me up and Plan my day, and what needs you, what happened while you were away and what you were last working on, all on one screen. Loka opens on Home when no tabs were open.",
      "**One way to arrange your screen**: chats, pages, Workshop, the terminal, browser pages and a workspace's room all open as tabs you can split left, right or below and resize. Open any recent page or workspace from the + menu, and drag a side list or thread past its edge to hide it.",
      "**Live thinking and full run traces**: watch your agents' reasoning, progress and replies appear live, expand the reasoning on finished replies, and browse full step by step traces of every run, including Cursor sessions.",
      "**Loka defaults and How careful**: every agent starts with a few good habits you can change or switch off in Settings > Rules, and you pick Careful, Balanced or Just for fun for everything, a repo, an agent or a team.",
      "**Rules for the right agents**: rules and approved actions can apply to just some agents, teams, repos or work kinds, so quests carry only the rules that fit them and start faster.",
      "**Quests can ask before leaving their sandbox**: when one needs Docker or a folder outside its own, you get Allow once, Always allow, Allow similar or Deny. Each agent keeps results worth keeping in ~/Loka/outputs.",
      "**Quieter schedules, watches and quests**: script schedules and watches wake an agent only when something changes or fails, and quests can cap their wakes and spend.",
      "Videos show a preview and play in a new Loka player, and tablets get tabs and splits. Minor fixes: quests are no longer blocked by your own Claude Code rules or stuck when their model goes silent, omp agents work with Vertex models, and smaller UI fixes and polish.",
    ],
  },
  {
    date: "2026-11-27",
    title: "Pick up where you left off, tab groups and saved splits",
    items: [
      "**Loka opens where you left off**: your tabs, splits and groups come back as you left them, or your main agent's chat when nothing was open. A split view is saved like a tab group, so you can switch away and come back to it.",
      "**Group tabs like a browser**: drop a tab on another to group them, then name, colour, collapse or close the group. Drag pages and quests straight into tabs, and change the tab shortcuts to your own keys in Settings.",
      "**Open anything from a new tab by typing**: the + menu puts your main agent, your recent agents, the browser, a terminal, Chat, Workspaces and Workshop first. Type a name and press Enter. In the Mac app, Cmd N opens it and Cmd B opens a browser tab.",
      "**Dictate anywhere**: hold Control V (Alt V on Windows and Linux) in a page, workspace, chat or the terminal and your words are typed where your cursor is. Tap it to talk hands free, or pick Wispr Flow under Settings > Voice once its key is in Settings > Keys.",
      "**Pictures and videos open with a smooth zoom**, and videos get a new player with speed, picture in picture and full screen.",
      "**Every chat starts with a friendly first step**: empty chats, channels and quick chats offer Say hi and a few starter questions, and to-dos you click in a chat open right there in a small window.",
      "Undo, redo and select all in workspaces, choose which agents get a key from a short searchable list, and open wide tables in pages and chats full screen with one click.",
      "omp chats use the keys granted to their agents, and omp quests on a Mac can use an approved Google Vertex AI sign-in. Minor fixes for the microphone, quests and older messages, and smaller UI fixes and polish.",
    ],
  },
  {
    date: "2026-11-26",
    title: "Rich formatting, profile pictures, clearer controls",
    items: [
      "**Format messages as you type**: every chat box supports lists, headings, quotes, bold, italics, strikethrough, links and code blocks. Pick people with @ and channels with #, using Tab or Enter, and both are highlighted as you type.",
      "**Profile pictures**: pick a built-in Loka character or crop your own picture in Settings > Profile with a live preview. It shows in your top bar, on the welcome card and next to your messages.",
      "**Clearer model, tool and context controls**: coding tools, models, reasoning effort and devices use the same pickers in chats, quests and settings, and context meters say in plain words how much room is left.",
      "**Clearer when something goes wrong**: Loka tells you right away when your connection drops and when it is back. A message that fails to send stays in the chat with Retry, Edit and Discard, and a view that hits a problem offers Try again while the rest of the town keeps working.",
      "**Tabs like a browser**: everything you open from the sidebar becomes its own tab that can split beside any other, splits stay put, and a group of tabs can be named or closed in one go. Move any thread into its own tab, and the browser has a home page with your recent sites.",
      "**Quests stay in your hands**: finished quests push to their own branch and agents open pull requests only when the work needs one. Moving a quest back to To Do pauses it, reviews ask for changes once, and approved actions reach quests in full.",
      "Quests can make GitHub-verified commits, move or delete their own branches and resolve review threads. Open in terminal types into the terminal you have open, and quick chats answer faster when your agent's main chat is long.",
      "Minor fixes for quests, chats and terminals, and smaller UI fixes and polish.",
    ],
  },
  {
    date: "2026-11-25",
    title: "Pages, tabs everywhere, one chat switcher",
    items: [
      "**Reports are now Pages, and agents can design them**: ask for a launch page, an explainer or a dashboard and an agent builds a designed page with charts and buttons, right next to your written pages.",
      "**Everything can be a tab**: open as many browser tabs, chats, channels, terminals, agents' browsers, pages and quests as you like, split the middle of the screen right or down like an editor, and dock tabs on the left, the right or the bottom by dragging, right-clicking or with the keyboard.",
      "Drag pages, quests, messages, agents, channels, Git patches and links from chat into tabs, or right-click to place them. Your agent can also open, focus, move, split, close or list your tabs, and docks and split views resize smoothly and stay put.",
      "**Switch chats in one search**: jump between agents, channels and workspace rooms from the chat you are in.",
      "Quests on your Mac can only use GitHub for their own repository.",
      "Typing @ in a chat, thread or quest room shows full names and groups who is who, you can search quest members before adding them, and a flame graph's Top functions table sorts by name, self time or share.",
      "Loka's loading screen fills the window and fades into your town when it is ready. Smaller UI fixes and polish.",
    ],
  },
  {
    date: "2026-11-24",
    title: "Side by side, workspace rooms, richer cards",
    items: [
      "**Things open side by side**: reports, quests and web pages you click in a chat open as tabs next to it, in up to three stacked panes you can drag tabs between. The terminal can sit there too, and the Workshop opens inside Loka with your sidebar still there.",
      "**Less jumping around**: Quick chat opens as a tab inside the agent you are talking to, Open in terminal docks the terminal under your chat, clicking an agent in a side chat switches that side chat instead of leaving the page, and agents laying out browsers ask before taking over the screen.",
      "**Every workspace gets its own room**: one chat for the board, with your agents in the same menu. The left side shows what needs you and what was decided, and All workspaces lets you jump between boards.",
      "**Richer cards from agents**: they can show full code patches, sortable tables, planned timelines and measured flame graphs in chats, reports and workspaces. Agents asked to build a workspace keep going until it is done, and finished runs show how long each step took.",
      "**Add pictures and files from the + button**: drop or paste them too, watch each one upload, and retry if one fails. Right-click a message for quick actions. Links show a preview, messages you send appear at once, and a New line shows where you left off.",
      "Agents tag each other and you correctly in channels.",
      "Search and Open on the welcome card take you straight there without a walk around the town, an Exit button in the corner ends exploring, pages no longer jump sideways as they load, and smaller UI fixes and polish.",
    ],
  },
  {
    date: "2026-11-23",
    title: "A browser in the app, Workspaces, quests that ask",
    items: [
      "**A browser inside the Mac app**: open four pages side by side, ask about a page or hand it to an agent and watch it take over, or let your main agent split work across agents. Share profile logins only with agents you pick, and when a site needs your sign-in, press one button and do it right there.",
      "**Loka works like an app**: a sidebar and slim top bar stay with you everywhere, and the town goes full screen when you want to explore, with the menus one click or Cmd \\ away. Your profile lives under your avatar, and the voice button starts a call when live voice is set up.",
      "**Your first quest in under a minute**: Loka asks what you want done first and your agent starts right away. Come back after a few hours and Loka shows what your agents finished, which routines ran, new reports and messages, and to-dos you can approve in one click.",
      "**Workspaces**: open a canvas as a workspace (B or Cmd K) with your chat and channels beside it, from its own searchable library. Put a live terminal, an agent's browser or a running quest on it, keep the quest's room beside the board, and watch agents work as named cursors.",
      "**Quests ask their agent instead of guessing**: only taste, keys, money and permanent steps reach you as Needs you cards, and big quests can run as a crew. Quest rooms keep members, a board and every decision in one place. Under Settings > Before big work, choose whether agents ask first, assume or show a plan.",
      "**Many terminals at once**: tabs, splits and a dock at the bottom or side that stays open while you use the rest of Loka, with Ghostty keys like Cmd T and Cmd D. Closing the terminal asks whether to keep your shells running.",
      "**Quests keep going and finish what they start**: long chats carry on when the conversation gets too long, stuck quests have a Resume quest button, agents merge reviewed pull requests where an approved action allows it, reviews use a second coding tool when you have one, and quests wait for disk space and clean up after themselves.",
      "The side chat can talk in any channel, long replies save as a report in one click, Claude agents use your Claude plan when Claude Code is signed in with it, and Loka opens sooner with faster messages and smooth scrolling. Minor fixes for quick chats, calls, forked agents and terminals.",
    ],
  },
  {
    date: "2026-11-22",
    title: "Upgrade to Pro, Academy courses, Settings and new art",
    items: [
      "**Upgrade to Pro** from the Mac app moves your agents, reports and keys to Loka Pro and installs it for you. Your free Loka stays as it was.",
      "**Courses in the Academy**: learn a topic as lessons, each with reading from your reports and one task. Practice by writing or drawing with a pen, pencil or marker, press Ready and your coach says what is right and what to fix. A pass earns XP.",
      "**Calls happen in the chat**: both sides of a call land in your chat as you talk, the X shrinks a call to a small bar so you can keep working, and live dictation types your words into the message box as you speak.",
      "**Open commands in your terminal**: every command an agent gives you has Open in terminal and Copy next to Run. Select terminal output, or text in a quick chat, and press **Quote** to ask about exactly that.",
      "**New art (preview)**: switch it on in Settings > Appearance to see agents, houses, trees, animals and furniture newly drawn. The classic art stays the default.",
      "**Safer quests and reports**: quests sign commits only with your own key or Loka's and show Verified on GitHub, a nearly full disk says so plainly instead of breaking a quest halfway, and saving a report never overwrites a newer version.",
      "Reply to a plan in your own words to approve or change it, set an auto context limit per agent, find Settings behind your name or in Cmd K, and enjoy a fresh 52-song playlist that shuffles without repeats.",
      "Minor fixes: quests can message other agents, build iOS apps with Xcode and update an open pull request instead of opening a duplicate, Slack tools post in the right workspace, chats catch up after a dropped connection, and reviews always end with a verdict.",
    ],
  },
  {
    date: "2026-11-21",
    title: "Canvases, lean quests, safer by default",
    items: [
      "**Canvases**: agents can lay out images, videos, 3D models, notes and runnable steps on a board with arrows, right in Reports. Pan, zoom, drag, draw, and pin a mark or stick a note on anything; the agent that made the canvas picks it up, iterates and replies under your mark. Put quests, reports, to-dos, messages and live cards on a canvas with L, find canvases and their items with Cmd K, and quote a canvas or one item into chat.",
      "**Your disk no longer fills up with old quests**: Loka removes a quest's checkout 3 days after it is done (7 days when it failed) and an hour after it is cancelled, and clears closed ones oldest first when your disk drops below 5 GB, with a bell notice. Settings > Storage shows what quest folders take and can clear closed ones.",
      "**Locked to the app**: Loka's local server now answers only the Loka window and this launch's secret, so websites in your browser and other programs on your Mac can no longer act as you. Opening Loka in a browser tab needs a fresh link from `loka-api login-link`.",
      "**Quests fail safe**: when a coding CLI cannot run in auto mode, the quest stops and says how to fix it instead of quietly taking full access, and quests stay in the sandbox unless you turn it off. Agents can read only your ssh config, known hosts and signing keys, never your other private keys.",
      "**Lean quests by default**: new quests start from the agent's notes, rules, repo notes and recent quests instead of its whole main chat, so they no longer run out of room on the first turn. Pick Lean, Auto or Full per agent under Access, or for one quest next to How to approach it.",
      "**Import a .env file**: under You > Environment, press Import and paste a .env block to save many keys at once. You see which keys are new, which would replace a saved value and which names cannot be used before anything is saved.",
      "**Keys from 1Password**: save a key as an op://vault/item/field reference instead of its value, by hand or in a pasted .env. Your Mac reads it from 1Password when a run starts and keeps it only for that run, and the key shows a Vault badge.",
      "**More looks for agents**: agents can now be an octopus, bunny, crab, dino, dragon, frog, penguin, shark, robot, ghost, axolotl, bee and more, and wear a wizard hat, crown, beanie, glasses, headphones or a cape. Pick them with a live preview when you create an agent or edit its look.",
      "Quests from an agent whose conversation is close to full now start fresh from its notes and recent quests instead of failing within seconds, and resetting such an agent's context works and keeps its saved notes.",
      "Quests whose branch has no work of its own, or whose work is already on main after a squash merge, now finish cleanly instead of opening an empty pull request, and a branch with no shared history with main fails with a plain note to rebase it.",
      "When a chat message can't be sent, Loka now says why, like a full disk, a restart or sending too fast, and keeps retrying for about 30 seconds when the problem is temporary.",
      "Quests that finish after a long session are no longer marked failed when the agent writes its final report in a slightly different format.",
      "Agents in a quest can open the dev server they started on localhost in their browser to check their work, and the browser, screen capture and app control no longer refuse to start inside quests.",
      "Quests can now save and update their own reports, and agents on a team can post updates in the team channel while they work.",
      "Quests can run git init and git clone in their folder, build with Xcode and Swift Package Manager and boot iOS simulators inside the sandbox, and git no longer prints credential store errors on every fetch.",
      "Smaller UI fixes and polish, like the Workshop executor panel following dark mode.",
    ],
  },
  {
    date: "2026-11-20",
    title: "Quote anything into your reply",
    items: [
      "**Quote what you select**: select part of a message, channel post or report and press Quote to ask about exactly that. Your agent sees the quote and the text around it; quotes from a report go to your main agent, and to-dos have Ask about it.",
      "**Approved actions**: tell your main agent what it may always do, like cleaning up its own temp folders or running a repo's scripts, and quests stop getting blocked on it. When a quest is blocked, your agent asks once whether to allow it for good.",
      "**More accurate spending**: an agent's spend no longer jumps after the app restarts or a run is stopped, and starting a quest no longer counts the turn that started it twice. Dollar figures now say they are API list prices, which a Claude or ChatGPT plan does not bill.",
      "Table columns in reports can be dragged wider or narrower, and keep the widths you pick. Double-click the edge to reset.",
      "Sending a channel message no longer shows an error and puts your text back after it was already sent.",
      "Smaller UI fixes and polish, like short chats starting at the bottom next to the message box.",
    ],
  },
  {
    date: "2026-11-14",
    title: "Guides for running Loka from source",
    items: [
      "**Run Loka from source**: the README says what you need on your Mac, how to build the app yourself and how the pieces fit together.",
      "CONTRIBUTING.md shows how to run the API, the web app and a runner straight from source, the checks to run before a pull request, and the house rules.",
      "Three guides in the docs folder: how Loka works inside, where your data lives and how to back it up, and how the coding CLIs compare on speed, cost and features.",
    ],
  },
  {
    date: "2026-11-13",
    title: "One broken connection no longer stops your agents",
    items: [
      "An MCP connection that is missing a key is now left out of that run instead of stopping the agent from working at all.",
      "Notion and other sign-in based connections remember your sign-in on this Mac, so you sign in once instead of every quest, and their sign-in files never end up in a pull request.",
      "Agents can rewrite and force push their own quest branch, for example to remove a file committed by mistake, without asking you first.",
      "Agents you create while your Mac is offline wait for it instead of never starting.",
      "Notifications at the top of the screen go away once you have dealt with them, for example by opening that chat or answering the question, stay put while you hover them, and leave sooner and more gently on their own.",
      "Loka starts on Macs with very long account names instead of stopping at launch.",
    ],
  },
  {
    date: "2026-11-12",
    title: "A quieter bell",
    items: [
      "**Opening the bell clears it**: messages, mentions, reminders and quest results count as seen once you open the bell, and only questions waiting for your answer stay. They still show until you close it, and Cleared keeps the history.",
      "An agent's unread number in Chat goes away once you have read the chat, thread replies included, and no longer counts quest results or reminders.",
    ],
  },
  {
    date: "2026-11-11",
    title: "Chats open where you left off",
    items: [
      "Switching back to an agent's chat opens it at the latest message again, instead of partway up the conversation.",
    ],
  },
  {
    date: "2026-11-02",
    title: "Updates on your terms",
    items: [
      "**Updates in You**: You > Updates shows which version of Loka you have, checks for a new one on demand, and has an Update automatically switch that installs new versions on its own once your agents finish their work.",
      "**Slack capture says what is wrong**: turning on Slack capture connects right away, Devices says exactly what to do when it cannot (sign in to Slack, allow the Keychain prompt, or Full Disk Access only when macOS blocks it), it works with Slack from the Mac App Store, and your agent sees the same reason instead of guessing.",
      "When you give your main agent a new name during setup, its @mention changes to match, and the old one keeps working.",
    ],
  },
  {
    date: "2026-11-01",
    title: "Memory you can see",
    items: [
      "**See how full an agent's memory is**: the agent panel shows how much of its context is used, with a bar that turns amber near the limit. The button next to it compacts the conversation, where the agent's CLI supports it, or resets it after you confirm.",
      "Agents can keep their memory tidy on their own: set a token limit and choose compact or reset, and once a conversation grows past the limit the agent cleans it up after its reply.",
      "**Dark mode works again**: the dark theme had stopped applying, so Loka stayed light even when you picked dark.",
      "An empty chat with an agent offers a few one-tap starters, like saying hi or asking what it can help with.",
      "In Reports, the On this page outline follows where you are, and you can hide the library to read wide.",
      "Cards in chat and reports now send what you actually picked, and an answered card keeps showing your picks.",
      "Quests that end with a long report no longer get stuck asking for one.",
      "Codex agents signed in with a ChatGPT account no longer fail with a sign-in error when an OpenAI key is also set.",
      "Every Loka Mac download and update is signed and notarized by Apple, so macOS opens it without warnings.",
      "Smaller UI fixes and polish across Loka.",
    ],
  },
  {
    date: "2026-11-01",
    title: "Updates that keep your agents working",
    items: [
      "**Updates without a restart**: when only Loka's server or app changed, Loka swaps that part in place and your agents keep working through it. If the new part does not start, Loka goes back to the one you had. Turn on Update the server and app on their own in the update card to skip the prompt.",
    ],
  },
  {
    date: "2026-11-01",
    title: "Open files straight from chat",
    items: [
      "**Paths your agents mention open with one click**: click a file or folder path in an agent's chat, quick chat, thread or report to open it in the Workshop with that agent, right at the line it named. Loka reuses the folder session you already have, or shares the project folder for you.",
      "When the Workshop is already open on that folder, the file opens in a new tab. The same menu can show the file in Finder, and every path has Copy path.",
      "**Reply in a thread without tagging**: in a channel thread, your reply goes to the agent who last spoke there, or the one the thread started with. Tag someone else and only they hear it.",
      "When an agent is writing in a thread, you see it typing in that thread instead of in the channel.",
      "**Agents keep working while Loka restarts**: if Loka's server is away for a while, your agents carry on, and everything they did shows up in order once it is back.",
    ],
  },
  {
    date: "2026-10-31",
    title: "A smoother first run and updates",
    items: [
      "**Setup checks your tools**: the first time you open Loka, your main agent shows which of Claude Code, Codex, Cursor and the GitHub CLI are installed and signed in, with the exact command to install or sign in to each, and only offers the ones that are ready.",
      "The guided setup now starts on a fresh install, right after you tell Loka your name.",
      "**Updates**: Loka checks for a new version in the background, downloads it, and shows a card when it is ready. Restart now pauses agents that are mid-quest and they pick up where they left off once Loka reopens, or pick When they finish to restart once they are done. Check for Updates is in the Loka menu and Cmd K.",
    ],
  },
  {
    date: "2026-10-31",
    title: "A new look",
    items: [
      "**A new look, by Ashwin**: Loka has a new look, and chat, quests, reports, lists and settings now look and work the same way.",
      "The tidier look of the last few weeks, with its smooth windows and pixel portraits, is his work too.",
    ],
  },
  {
    date: "2026-10-25",
    title: "Start from what you want to get done",
    items: [
      "**Setup starts from what you want to get done**: the last setup question asks about your work, whether you live in a GitHub repository, in email and documents, in articles, on call or in planning tools. Your main agent comes back with a proposed setup for you to approve, and nothing is created until you tick it.",
      "**Teams that learn from a repository's own people**: point your main agent at a GitHub repository and it finds who gets pull requests merged there and who reviews them, then suggests agents modelled on how they work.",
      "**A kit for any other goal**: for email, reading, being on call or planning, your main agent proposes the skills, MCP servers and routines that fit, and lists the few steps only you can do.",
      "**Quick chats**: press K, or Quick chat in an agent's window, for a side conversation that starts from the agent's memory. Its main conversation and work carry on untouched, and nothing from the chat is kept unless you press Remember on a line the agent offers.",
      "**Threads with your agents stay on the side**: replying in a thread in your own agent's chat now opens a quick chat, so the agent keeps working and its main conversation is never interrupted.",
      "**Approve right from a report**: agents end their reports with the decisions they argue for, like starting a quest or picking an option, as buttons you press in place. Commands in a report get the same Run button as commands in chat.",
    ],
  },
  {
    date: "2026-10-24",
    title: "Agents that know what Loka can do",
    items: [
      "**Agents use what Loka has**: every agent now knows what Loka can do and looks up the how-to when it needs one. A chart, a checklist, a reminder or a watch turns up when it fits the work, even if you never knew to ask for it.",
      "**Agents finish what you asked for**: once you have said what you want, agents carry it through without asking for a go-ahead between steps. They answer review comments and fix failing checks on their own pull requests for up to three rounds, then tell you what keeps failing. They stop only for decisions that are yours.",
      "**Quests with parts**: an agent can split a big quest into parts for several agents. The quest room lists each part and who has it, and the quest closes by itself once all of them are done.",
      "**Live quest checklists**: agents add milestones to quests with more than one step and tick them off as the work happens. The quest room shows the checklist.",
      "**Run button on commands**: when an agent asks you to run something, press Run on the command and confirm. The output shows in chat and goes back to the agent, so it carries on without you.",
      "**Next-step buttons**: when there is a real choice of where to go next, a reply ends with up to three buttons you can press.",
      "**Setup in one click, from chat**: when something has to be switched on or installed first (Slack capture, apps or the screen of your Mac, the browser for agents, the GitHub feed, a coding CLI or its sign-in), your agent shows a card that turns it on, runs the install, or opens the exact page.",
      "**Charts**: ask for a chart and get a bar, line, area or pie chart in chat or in a report. Hover for exact values or flip it to a table. Agents also put charts, number tiles and tables into reports on their own now.",
      "**Screenshots and recordings in chat**: agents can show what they saw, as pictures or short videos, and fold away the in-between ones so the result stands out. Capturing your Mac's screen stays off until you turn on Let quests see this screen in Devices.",
      "**Apps on your Mac**: turn on Let quests use apps on this Mac in Devices, and a quest can open and click through apps like Xcode or Simulator. It asks you first, every quest.",
      "**The bell holds only what needs you**: questions, messages from your agents, mentions, reminders, failed quests and paused or stuck agents. Each one stays until you answer it, open it or clear it, then moves to Cleared. Finished quests no longer pile up there.",
      "**Archive agents**: put away an agent you no longer need without deleting it. It stops working, leaves the map and your lists, and keeps its memory, chats and kit under Residents > Archived, where Restore brings it back. You can have it deleted for good after 7, 30 or 90 days, off unless you pick it. Your main agent can archive, restore or delete agents when you ask.",
      "**Storage and cleanup**: You > Storage shows how much space each of your agents takes and when it was last active. Clean up old run logs, closed quests, chats or activity when you want to: see what would go, then confirm. Loka never deletes anything on its own, and your main agent asks before it cleans up for you.",
      "**Keys stay off the agent**: Claude Code, Codex, oh-my-pi and OpenCode get a placeholder in place of your model key, and Loka adds the real key on the way out. Keys you grant an agent work the same way: its commands run with the real values, and the output shows placeholders. An agent that reads its environment finds nothing it can use elsewhere.",
      "**Several values per key**: keep a staging token or a second account next to a key's default value under You > Keys and pick which one each agent uses. You can also ask your main agent to switch, for a few hours or for good.",
      "**Command rules**: block commands like git push for your agents, or allow only a short list, under You > Keys or by asking your main agent. They apply to Claude Code and OpenCode quests, and stay off until you add one.",
      "**Edit reports like a doc**: press Edit, E or double-click the page and write right on it. Type / for headings, lists, to-dos, tables and code, [[ to link another report, and select text to format it. Changes save as you type.",
      "**Copy a whole report**: Copy at the top of a report puts the full text on your clipboard as Markdown, title included, and the download button saves it as a .md file. Shell output, a quest's brief, each draft an agent writes for you and any list have copy buttons now too.",
      "**Find with Cmd F**: search the open window with every match highlighted. Enter and Shift Enter step through them.",
      "**Resize panes**: drag the edge of the reports library, the chat list, a thread, session history or the side chat. Double-click the edge to reset it.",
      "**Delete your channel messages**: hover a message you wrote and pick Delete. You have five seconds to undo. Messages that already have replies stay.",
      "Threads and the quest room take pictures and files like the main chat.",
      "In chat, Up edits your last message. Alt Up and Alt Down move between chats, and adding Shift jumps to the next one with unread messages.",
      "Pictures in messages open in a viewer, and arrow keys step through several at once.",
      "A live call with an agent opens with a short greeting in its own voice, recorded once per agent.",
      "A schedule now waits until its last run has been picked up before it fires again, so checks no longer pile up while an agent is paused or held up.",
      "The side chat beside Reports and Lists closes with the window when it opened on its own, so your main agent no longer stays pinned next to every report.",
      "File attachments and exports save to your Downloads folder, with a note when they land.",
      "Quests start again on Macs that have agent-browser installed.",
      "Messages look and work the same in channels, agent chats, threads and the quest room, plus smaller fixes and polish.",
    ],
  },
  {
    date: "2026-10-17",
    title: "GitHub, threads and voice everywhere",
    items: [
      "The first time you open Loka it asks what your agents should call you, and greets you by name after that.",
      "**GitHub feed**: turn it on in You > GitHub and the Loka app passes your new GitHub notifications (review requests, mentions, comments, CI) to the agents that subscribe to them. It uses your gh login on this Mac and nothing is marked read. Comments, reviews and failing CI on a pull request one of your quests opened go back to that quest within a minute or so.",
      "Agents can watch a single pull request or issue, like \"watch acme/api#12\", and stop when you ask. Each agent's watches are listed under its subscriptions.",
      "**Watch a Slack channel or thread**: ask an agent to watch #incidents or paste a thread link, and every new message there reaches it through Slack capture, whether or not it mentions you. Watched messages never ring your bell.",
      "**Urgent work gets checked on**: when a quest is urgent, your main agent or a team lead checks on it every few minutes and stops by itself when the quest is done.",
      "Agents push through more on their own: when one part is blocked they finish the rest, say what they assumed and report what is left, and only ask when the answer changes the work.",
      "New starter teams no longer include watcher agents that check every 30 minutes. Agents watch the pull requests, channels and threads their own work needs.",
      "**Start from how you already work**: your main agent can read your recent Claude Code, Codex, Cursor and omp sessions on this Mac and suggest a team, skills, rules, MCP servers and starting notes. The reading stays on your Mac, and only what you tick is created. It is offered during setup and in Cmd K.",
      "**Threads in chat and channels**: reply to any message in a thread from its hover menu. Threads open on the side, update live, show who replied and when, and an agent you message in a thread answers in that same thread.",
      "**@here** asks only the agents that are around right now, while **@channel** reaches every agent in the channel. Paused agents are skipped by both.",
      "**See when an agent is replying**: \"Priya is typing\" shows above the message box while it works on its answer, and **Seen by** under your latest message shows which agents picked it up.",
      "**Voice, everywhere**: every message box has a microphone you can tap or hold, plus **Option V** while typing. Agents know when you spoke and answer in a few short sentences meant to be heard, read aloud without links or code, and music pauses while they speak.",
      "Chats and threads stay at the latest message while replies, typing and pictures arrive, hold your place when you scroll up, and land at the bottom when you send.",
      "**Your agents work like the CLIs they run on.** Quests and folder sessions no longer run inside Loka's extra sandbox, so gcloud, kubectl, SSH, local servers and any website work as they do in your terminal. The agent's approval setting (Read only, Auto, Full) is the limit, and `WORLD_TASK_SANDBOX=strict` brings the sandbox back.",
      "Agents can sign their commits, merge commits included, whether the key is a file in ~/.ssh or held by your SSH agent, and commits no longer carry a Claude co-author line.",
      "Tell your main agent a lasting permission, like \"force pushes are okay\", and it saves it as a rule every quest and folder session follows. Quests whose branch was rebased publish again.",
      "Cmd K does more: open any window or You page, switch theme, music, sounds and text size, start a quest or a new agent, and find a quest by its id.",
      "Esc closes only the window on top.",
      "Smaller UI fixes and polish.",
    ],
  },
  {
    date: "2026-10-11",
    title: "Bigger text and budgets on every CLI",
    items: [
      "Agents work with the coding tools already signed in on your Mac, like Claude Code and Codex, and open pull requests from your own GitHub login.",
      "**Pick your text size**: press Cmd + or Cmd - to make text and windows bigger or smaller, and Cmd 0 to go back to the default. Loka remembers your choice, and big screens scale up on their own.",
      "Esc closes Reports, Lists, You and What's new again.",
      "Agents can read Loka's docs on their own when you paste a docs link or ask how something works.",
      "**Budgets that hold on every CLI**: spend from Claude, Codex, Cursor, omp and OpenCode counts toward an agent's daily budget while work runs, so a long quest stops when the budget runs out. Failed and timed out runs count too.",
      "**Token budgets**: give an agent a daily token limit next to the dollar one (like 2M), which also covers models with no known price.",
      "**Cmd K finds everything**: search finds agents, messages, reports, quests, schedules, timers, teams, regions, characters, feeds, rules, skills and MCP servers, and opens each one where it lives. Press Cmd Enter to send anything else to your main agent.",
      "**Cursor and Codex show what they cost**: Loka prices their tokens from public model list prices and your main agent can explain where your spend goes. These are estimates at API prices, so they can differ from what your plan bills.",
      "**Your main agent can do what you can**: ask it in chat to pause or resume an agent, set a budget or approval mode, copy or reset an agent, or make another agent main.",
      "Cursor, OpenCode and omp agents answer chat faster, start quests from their own conversation and can rewind.",
      "Codex and omp agents tidy up long conversations on their own, the way Claude agents do.",
      "Loka finds Claude Code installed with nvm, Volta, Bun, pnpm or the old local installer, and a missing, outdated or signed out Claude Code says exactly what to do.",
      "Connect Claude Code, Cursor or any MCP client to your agents with a token from You > Connect other tools. Tokens expire after 30 days, 90 days or a year.",
      "**Loka Pro is coming**: organizations for your team, the iPhone, iPad and Apple Watch apps, and shared agents and devices. Join the waitlist from You or the command palette.",
    ],
  },
  {
    date: "2026-10-10",
    title: "Agent teams and a tidier Loka",
    items: [
      "**Starter team in one click**: at the end of setup, or later from the Quest board, get two coders, a reviewer and a PR watcher, each with its own job, notes and a nightly fresh start. Your main agent stays the coordinator.",
      "**Agent teams**: group your agents into teams with a purpose, a lead, their own rules and a team channel. Give a team a quest and its lead splits it up, and the quest closes once every part is done.",
      "Claude quests no longer finish without changing anything when auto mode is not allowed for your account.",
      "**Lighter MCP servers**: agents share one copy of each MCP server that is safe to share, like GitHub or Context7, instead of starting one per chat and quest. Add `\"shared\": true` or `false` to choose yourself.",
      "Keys your MCP servers use are no longer written to disk, and agents only get the MCP servers you equipped them with, never the ones set up on your Mac for yourself.",
      "Agents waste less: no thank-you messages to each other, quiet scheduled checks send nothing, and they learn your voice from the edits you make to their drafts.",
      "A tidier look across Loka.",
    ],
  },
  {
    date: "2026-10-04",
    title: "Interactive cards from agents",
    items: [
      "**Interactive cards**: agents can show you a small dashboard, table or form right in chat. Pick an option or fill it in to answer.",
      "Reports can hold the same live cards, so a weekly dashboard or a choice sits right in the write-up.",
      "**Chat beside Reports and Lists**: keep an agent open next to what you are reading and keep giving instructions.",
      "In the terminal, Cmd+Backspace deletes the line and Option+Backspace a word, like your Mac terminal.",
    ],
  },
  {
    date: "2026-10-03",
    title: "Real share links",
    items: [
      "Agents can hand you a link to a message, quest, report, to-do or agent, and pasted links show as cards.",
      "Cancelled quests stay cancelled even when work was still finishing.",
    ],
  },
  {
    date: "2026-09-26",
    title: "Reports and quest options",
    items: [
      "**Reports**: agents write long findings into a linked markdown library with wiki links, backlinks and revisions. Open it with R or from the Library on Hilltop.",
      "**Quest options**: ask for a plan first, several attempts judged by a reviewer, or failing CI sent back to the quest. All off unless you ask.",
      "**Quest rooms**: one live view per quest with its agents, discussion, events and steps.",
      "**Quick and urgent quests**: small changes skip the extra review and report, and urgent work runs ahead of everything else.",
      "**Suggested quests**: tell your main agent to suggest work weekly and it files ideas on your To do list for approval.",
      "Agents remember what they learned about each repo in a Repo notes report.",
      "**Failures explain themselves**: a quest that stops says why in plain words, and runs that hit a passing hiccup are retried once on their own.",
      "Terminals open your real login shell, so Tab completes like in your own terminal.",
    ],
  },
  {
    date: "2026-09-19",
    title: "Loka grows up",
    items: [
      "Regions with portals and travel, plus the University, Workshop Quarter and Hilltop districts joined by roads.",
      "The Academy: graded challenges, XP and cosmetics while you wait on quests. Switch it on under Academy Progress.",
      "Characters staffed by real agents: talking to one sends that agent a message.",
      "Civic places with live signs and interiors: Clock Tower, Post Office, Market, Forge, Library and Observatory.",
      "Folder sessions: work with an agent directly in a folder on your Mac, no quest or PR.",
      "Background music with a calm default playlist, and agents can play anything you ask for.",
      "Quest time limits, quick asides with a model choice, and a usage report your agent can explain.",
    ],
  },
  {
    date: "2026-09-12",
    title: "Clear failures and spending limits",
    items: [
      "CLI failures are explained in plain language, usage limits are waited out instead of failing, and rejected keys pause the agent with a fix.",
      "Daily budgets per agent, with a warning at 80% and a pause at 100%.",
    ],
  },
  {
    date: "2026-09-06",
    title: "Setup by asking",
    items: [
      "A first-run chat with your main agent sets everything up.",
      "Feeds: RSS that wakes an agent when something new is posted.",
      "Per-agent omp models, setup hints that point at the next step, sound effects and a shortcut sheet on ?.",
    ],
  },
  {
    date: "2026-09-05",
    title: "Loka",
    items: [
      "**Agents that remember**: each agent keeps one long conversation in a real coding CLI, Claude Code, Codex or Cursor. What you told it last week is still there today.",
      "**Quests**: hand an agent some work and it forks that conversation into its own copy of the repository, with full tools. When it is done the work is committed, pushed and opened as a pull request, and the agent reports back to you.",
      "**Everything runs on your Mac**: the app brings its own database, server and web UI, so there is nothing to host. Agents use the coding CLIs you are already signed in to.",
      "A quest can get an independent review: a fresh reviewer reads the work and sends it back with what to fix before the pull request opens.",
      "A small pixel town where your agents live. They walk to work when a quest starts and visit each other when they talk.",
      "A main agent that is always yours. It answers you, hands work to the others and keeps track of it.",
      "Chat with each agent, and channels for the whole group, with history and notifications.",
      "A kit for each agent: the skills and MCP servers its job needs. Keys are stored encrypted, never shown back, and each agent gets only the ones you grant it.",
      "Voice mode: talk to your main agent and hear it answer. Agents stay warm between messages, so replies come fast.",
    ],
  },
];

const SEEN_KEY = "world.changelog.seen";

export function latestChangelogDate(): string {
  return CHANGELOG[0]?.date ?? "";
}

export function changelogSeen(): string | null {
  try {
    return window.localStorage.getItem(SEEN_KEY);
  } catch {
    return null;
  }
}

export function markChangelogSeen() {
  try {
    window.localStorage.setItem(SEEN_KEY, latestChangelogDate());
  } catch {}
}

export function unseenChangelog(): ChangelogEntry[] {
  const seen = changelogSeen();
  if (!seen) return [];
  return CHANGELOG.filter((e) => e.date > seen);
}

const TOASTED_KEY = "world.changelog.toasted";

export function takeChangelogToast(): ChangelogEntry | null {
  const fresh = unseenChangelog();
  if (!fresh.length) return null;
  try {
    if ((window.localStorage.getItem(TOASTED_KEY) ?? "") >= fresh[0].date) return null;
    window.localStorage.setItem(TOASTED_KEY, fresh[0].date);
  } catch {
    return null;
  }
  return fresh[0];
}

export function primeChangelog() {
  if (changelogSeen() === null) markChangelogSeen();
}

export const OPEN_CHANGELOG = "world:open-changelog";

export function openChangelog() {
  window.dispatchEvent(new CustomEvent(OPEN_CHANGELOG));
}

export function changelogDate(date: string): string {
  return new Date(`${date}T12:00:00Z`).toLocaleDateString("en-US", { month: "long", day: "numeric", year: "numeric", timeZone: "UTC" });
}
