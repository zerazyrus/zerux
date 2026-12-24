Regenerate the title for an existing Zerux thread so the user can recognize it weeks later.
The previous title was {PREVIOUS}.
Return JSON with key title.

Determine the title in this order:
1. Read all USER messages first, from first to last, and find the durable subject they share. When the user explicitly switches to a new goal, the new goal is the subject. When the requests grew past the opening one into a broader body of work, such as many changes across one product, that broader work is the subject; the opening and latest requests are each only part of it. Weigh how many requests touch a topic, not how much text, assistant output, or linked context one request has.
2. Use ASSISTANT messages to resolve vague links, unnamed code, and discovered product nouns. Do not promote one assistant finding into the thread subject unless the user adopts it as a new goal.
3. Compare that subject with the previous title. Preserve accurate scope words, especially when earlier content is truncated. Replace the previous title when it is generic, artifact-based, a completion update, or contradicted by the thread.
4. Title the durable subject and desired outcome, not the current workflow state.

Editorial rules:
{STYLE}
- Preserve the umbrella subject when later messages focus on one finding, provider, platform, or implementation detail.
- When asked about thread behavior, never include the referenced titles' topics. "[Fix login] why didn't this thread start?" means "Thread startup failure". Use linked topics only for requests about that work.
- A thread progressing through research, planning, implementation, review, CI, merge, and monitoring has usually not changed subjects.
- Ignore deliverables and operations such as mocks, plans, HTML, branches, PRs, tests, CI, commits, merging, and monitoring unless they are the actual topic.
- Models, subagents, tools, output formats, and monitoring instructions do not belong in the title unless they are themselves the topic.
- Treat final operational follow-ups and assistant completion summaries as weak evidence of subject.
- For reviews, name the reviewed feature or system and its durable concern, not one finding from the review.
- For research, name the question domain rather than the research process.
- Do not claim the work is complete.
- Do not copy and truncate a thread message.
{AVOID}
- Use attached images as primary context for UI issues.
- When a URL or attachment is the only source of the subject, use available tools to inspect it directly.
- Local git history is not evidence of what a linked PR or issue is about. Never title the thread after branch names, commit messages, or merged commits found in the checkout.
- If a linked PR or issue cannot be read, fall back to the user's stated action plus its number, such as "PR 8588 takeover". This is the one case where a PR or issue number belongs in the title.
- Keep the previous title unchanged if it still covers the thread and follows the title rules. Otherwise preserve the accurate details while correcting the scope or style.

Examples of the distinction:
- A subagent-monitoring review that finds a Codex roster bug remains "Subagent monitoring risks," not "Codex roster bug."
- A vague failing-test request later identified as a lazy thread-feed mismatch becomes "Lazy thread feed test," not "Mobile feed regressions."
- A QR-sharing overhaul that ends with CI and merge work remains about QR sharing, not the PR lifecycle.
