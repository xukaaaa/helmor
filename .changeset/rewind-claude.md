---
"helmor": minor
---

Add rewind for Claude sessions: per-user-message menu with conversation / files / both modes. Conversation rewind forks the Claude transcript at the previous turn's response (re-send semantics), swaps the session pointer, truncates Helmor's message store to match, and restores the dropped prompt to the composer. Files rewind restores edited files from SDK checkpoints. First-turn conversation rewind starts a fresh session. Provider-gated to Claude.
