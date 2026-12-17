# Changelog

## 0.1.12

- Hide the local microphone muted message in the voice connection panel. The mute icon stays visible.
- Remove the unread inbox from the server rail. Per-channel unread indicators stay visible.

## 0.1.11

- Add independent widths for the server rail, channel sidebar and member/search panels.
- Add compact, comfortable and spacious chat density with adjustable message text size.
- Add an unread inbox that opens a conversation without marking it read.

## 0.1.10

- Batch local SQLite schema checks and skip rewriting the schema version when it already matches.
- Reduce repeated time-zone conversions and channel lookups while laying out chat messages.
- Look up only changed messages when saving incremental history updates, and reuse image pixels while resizing artwork.
- Reuse GPU texture views and video conversion settings across frames, and avoid copying silent voice payloads.

Performance gains have yet to be measured.

[Earlier releases](https://github.com/equalignorecase/Didcord/releases)
