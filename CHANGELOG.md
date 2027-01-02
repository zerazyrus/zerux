# Changelog

The `- ` lines under a version are the notes the app shows with its update.

## Unreleased

- Install this version by hand: download it from the release page and put it over the one you have. Zerux 0.6.2 and older cannot update to it by themselves, because the key that signs updates is new. Your chats and settings stay, and later updates install by themselves again.
- This version is for Macs with Apple Silicon and for Windows. On Intel Macs and on Linux, stay on 0.6.2 for now.
- Dictate instead of typing: press the microphone in the message box, or ⌘⇧D (Ctrl+Shift+D), and speak. Stop puts the text in your draft, Send sends it right away and Esc throws it away. Hold the shortcut to talk only while you hold it. Comments on files, diffs and replies take dictation too.
- Settings > Voice picks who writes it down: a model you download to your computer, Apple's dictation on a Mac with macOS 26, or OpenAI, xAI, OpenRouter or ElevenLabs with your own key. With the first two your voice never leaves your computer.
- Among the models is TinyASR by Telegram: 35 MB for Vietnamese, and quick without a graphics card.
- Settings > Voice also has a dictionary for names and terms, clean up by an AI model, filler words, translation to English, the order of your microphones with a test, and when a model leaves memory.
- A recording can also be attached as it is, for models that listen to audio.
- The iPhone app dictates too, with Apple's dictation, a model on one of your computers or a cloud service.
- Replies can be read aloud: press the speaker under a reply, or select a part of it. The word being spoken is highlighted, and a bar pauses, seeks and changes the speed.
- Settings > Voice picks who reads: the voices of your system, a model you download to your computer, or xAI, OpenRouter or ElevenLabs with your own key. For Vietnamese, Supertonic 3 (313 MB) reads on your computer.
- Signing OMP in to the CloudGO AI Gateway works on a new computer without Git: on Windows it installs Git, the Visual C++ runtime and Bun for you, on a Mac it waits while you install the Command Line Tools.
- When a sign-in command fails, Settings shows the reason it gave.
- On a Mac, Zerux keeps its one icon in the Dock after an update, instead of showing a second one beside the icon you pinned.
- On a Mac, typing in the chat is no longer cut off when an agent clicks or types in a browser tab, or when a page there focuses a field by itself.

## 0.6.2

- OMP reaches the CloudGO AI Gateway outside the company network too. Enter the VPN key when you sign in to the gateway: only what OMP sends to the gateway takes the VPN, and only where the gateway does not answer directly.

## 0.6.1

- On the iPhone, OMP threads show the OMP logo instead of the Codex one, and threads always name the computer they run on.
- On a Mac with a 120 Hz display, animations run at the full rate of the display, such as a thread moving between groups in the sidebar.
- On a Mac, the sidebar no longer skips drawing threads outside the view, which could leave a thread blank after it moved to Settled.

## 0.6.0

- Tasks in the sidebar shows your CloudGO PMS tickets and tasks, with the overview, SLA and KPI dashboards and daily and weekly reports. Take a task to start a thread for it; its Task tab edits the ticket, changes the status, logs time and closes it. Connect your account in Settings > Integrations.
- `zerux pms` does the same from a terminal, and Settings > Integrations installs the skill that teaches it to your agents.
- Source Control in the right panel stages, discards, commits, pulls and pushes, compares files side by side, and finishes or stops a merge or rebase.
- Git Graph in the right panel draws the branches and commits of the repository, with checkout, cherry-pick, revert, reset, tags and stashes in their menus.
- SFTP in the right panel browses a project's server, uploads, downloads and compares files, uploads on save and opens an SSH terminal. It imports the settings of the VS Code SFTP extension.
- OMP writes thread titles, branch names, commit messages and reports, with the small model of its own settings. Settings > Text generation picks another.
- Files of a thread that works in its own worktree open and save in the Files tab.
- Agents can list, add, change, delete and clone your projects. They only change them in a thread with full access that is not in Plan mode, and the folder of a deleted project stays on disk.
- ACP agents such as OMP can call Zerux's own tools from their terminal and scripts with `zerux acp-mcp-call`, without anything to set up.

## 0.5.1

- On Windows the separate title bar is gone: the minimize, maximize and close buttons are in the header of Zerux. Drag the header to move the window, and double-click it to maximize.

## 0.5.0

- Sign in to Zerux Connect with your Google account, at the bottom of Settings: your computers find each other and connect by themselves, and their projects, threads, files and terminals appear beside your own. This needs a small account server of your own; the sign-in links to the setup guide. Pages on another computer's own localhost cannot be opened from here yet.
- Zerux has an iPhone app: chat, approvals, diffs, files, terminals, usage and settings of all your computers. You build and install it yourself with Xcode; the README tells how.
- Settings > Sharing & access decides who may use this computer. Publish it to your account, and turn on Require approval for new devices if signing in should not be enough: a new device then waits until you approve the number it shows.
- Without an account, turn on Tailscale or your own server there, choose Create link and scan the code. With your own server there is nothing to install on the other device, and each one has to be approved.
- Settings > Environments lists the other computers, and adds one by its pairing link.
- Sharing & access lists every device that has access and when each of your computers last saw it. Revoking one cuts it off at once.
- Turning off a way for other devices to reach this computer also cuts off the devices that are using it.
- Pages of other sites can no longer send requests to Zerux on this computer.
- Settings > Providers is a compact list with each agent's details beside it, in the order Account, Launch settings, Appearance and Models. Removing or resetting an agent is in its … menu.
- A file link in a chat opens in a dialog. Settings > Chat > Open file links in switches it to the side panel.
- When the sidebar shows only some projects, their names stand above the threads; click them to show all projects again.
- Settings > Projects removes a project straight from the list.
- The arguments of an MCP server have a row each, so one with spaces needs no quotes.
- When a setting differs between your computers, its layers menu shows each value and applies one to all of them.
- Saving a file that changed on disk while you were editing asks first instead of replacing it.
- Typing fast in a terminal no longer mixes up the letters.
- The 3 key works again in terminals and shortcuts.

## 0.4.0

- Antigravity keeps several Google accounts: save the one you use, add others, and select one in Settings > Providers without signing in again. A turn that is running stays on its account; the next one uses the account you selected.
- The Antigravity settings show which account is signed in. Signing in to another account works while one is signed in; before, the button did nothing.

## 0.3.1

- Closing Settings, Usage or a dialog with Esc no longer draws a ring around a button; rings show only while you move with Tab, the arrow keys or F6.
- After closing Settings or Usage with Esc you can type in the message box right away.
- Answering an agent's question no longer shows an error when the agent finishes right after the answer.

## 0.3.0

- Zerux runs on Windows 10 and 11 (x64), on Linux (x64, as an AppImage or a .deb) and on Macs with an Intel processor. The app updates itself on all of them, except when installed from the .deb.
- On Windows and Linux there is no browser inside the app yet, so pages open in your own browser. On Windows, terminals and project scripts run in PowerShell, and there is no `zerux` command yet.

## 0.2.2

- Deleting a thread now removes its messages, attached files and terminal history from this computer, and its side chats go with it. This cannot be undone. Threads you deleted in earlier versions are cleared the first time this version starts. A deleted thread that a fork still shows keeps its messages until the fork is deleted too.
- OMP is a provider: add it in Settings > Providers, where Zerux also installs it and signs it in to as many model providers as you use.
- OMP signs in to the CloudGO AI Gateway with a key; Zerux installs and sets up `ckit` for it, and shows how much of the key's budget is left under Usage > Limits and with `/usage-limits`.
- The card beside a thread shows the usage limits of its agent; right-click the card to hide them.
- Signing an agent in from its terminal shows that terminal's text again, instead of an empty box.

## 0.2.1
- A project's own settings file is now `zerux.json`, and new branches start with `zerux/`.
- Setup scripts and terminals get `ZERUX_PROJECT_ROOT` and `ZERUX_WORKTREE_PATH`.
- Agents see Zerux's own tools as the MCP server `zerux`.
- Smaller download: translations of features Zerux does not have are gone.

## 0.2.0

- New interface, with chat threads for Codex and Claude next to terminals.
- Worktree per thread, diffs per turn, commit, push and pull requests, and going back to an earlier message.
- Agents of the ACP Registry, MCP servers for every agent, and importing earlier Claude and Codex sessions.
- Projects with several repositories, scheduled tasks, usage and cleanup.
- Interactive MCP apps in the chat, `/goal` and `/compact`, find in a thread, and pasted keys kept out of the conversation.
- Built-in browser that agents can drive, with cookies imported from your other browsers.
- `zerux .` opens a folder from the terminal; install it in Settings > About.
- System notifications when a thread finishes or needs you.
- Closing the window keeps agents running; the Dock icon brings it back.
