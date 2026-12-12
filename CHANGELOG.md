# Changelog

## 0.1.10

- Batch local SQLite schema checks and skip rewriting the schema version when it already matches.
- Reduce repeated time-zone conversions and channel lookups while laying out chat messages.
- Look up only changed messages when saving incremental history updates, and reuse image pixels while resizing artwork.
- Reuse GPU texture views and video conversion settings across frames, and avoid copying silent voice payloads.

Performance gains have yet to be measured.

[Earlier releases](https://github.com/equalignorecase/Didcord/releases)
