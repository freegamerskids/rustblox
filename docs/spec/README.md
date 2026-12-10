# Behavioural specs

Each file here describes one observable behaviour of the original engine so it can be reimplemented. Use one file per subsystem topic, for example `formats-binary-chunks.md` or `dom-parenting.md`.

Every spec contains:

1. **Scope**: what this spec covers.
2. **Sources**: public documentation, the open-source Luau project, community format docs, or black-box observations (the input you gave and the output you observed).
3. **Behaviour**: layouts, semantics and edge cases, written in your own words and tables.
4. **Test vectors**: inputs and expected outputs that an implementation can test against.

Specs never contain decompiled or disassembled code, pseudocode derived from it, or bulk-copied tables or strings from the binary. See the clean-room policy in `/AGENTS.md`.
