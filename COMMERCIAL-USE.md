# Shipping a game with Kardyn

Check the license included with the engine version you use. This guide
summarizes the [Kardyn Community License v1.0](LICENSE). The published
[v0.1.0 source](https://github.com/kardynlabs/kardyn-engine/tree/v0.1.0)
was released under MIT or Apache-2.0 and keeps those terms.

You can sell your game and keep your earnings. Include the engine license,
applicable attribution and third-party notices, and any relevant NOTICE
entries with your game. See Section 4(d) for the full list.

| What you ship | What to submit |
| --- | --- |
| A paid game using an unchanged build from source | Nothing |
| A game with your own scripts, art and an independent plugin | Nothing |
| A free, noncommercial game with a renderer patch | Nothing while it stays noncommercial |
| A paid game using that patch, or an update that adds ads | Submit the renderer patch first |
| A commercial update that also changes physics | Submit the new physics changes before the update |

The same rule covers hosted games. If you run a modified server for a
subscription game, submit the engine patch before enabling paid access.
Your separate server logic stays private.

## Submitting a patch

Keep engine changes separate from private game files. Start from the
Kardyn revision you used, include all engine changes, and add a minimal
test or reproduction without secrets or proprietary assets. Follow the
[contribution steps](CONTRIBUTING.md) and sign the [CLA](CLA.md).

You can ship as soon as you have submitted the complete pull request
and signed the agreement. Keep the link for your records. A maintainer
can decline the patch without blocking your release.

Bundle the runtime with the game. The license does not allow distributing
a separate engine download or selling a renamed engine.
