# Changelog

## 0.1.14

- Fix sign-in and connection failures reported as "Discord blocked this request" (code 40333) in 0.1.13.
- Wait out a rate limit without a stated delay instead of ending the session.
- Name the refused request in "Copy failure details", without IDs, tokens or message text.

## 0.1.13

- Sign in with email or phone and password, two-factor codes, or a QR code in a native form.
- Check that Discord's REST and Gateway sessions belong to the same account before opening chat.
- Explain rejected sessions and drop saved logins that Discord no longer accepts, while keeping other saved logins.
- Keep sessions running on large servers and when a single route is rate limited.
- Show voice room duration before joining and observed durations for participants.
- Ship a macOS disk image with releases.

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
