# The meeting list

![The meeting list](images/meeting-list.png)

The left pane lists your meetings; click one to open it on the right.

- **Upcoming**: meetings that haven't ended yet, in time order, the one in progress first (also when its call runs
  over the scheduled end). Grouped by day (Today, Tomorrow, then the date).
- **Earlier**: meetings that have ended, newest first, grouped by day. With nothing upcoming there is no Upcoming
  label or Earlier divider.
- Day headers stay pinned while you scroll through their day.
- The line under the search box says when the calendar was last refreshed ("Updated 14:00"), or why the refresh
  failed and what to do about it. The round arrow beside it (**Refresh calendar**) refreshes now.
- The top bar has [Search](search.md), **Filter** ([below](#filtering-the-list)), **Import** ([Importing](importing.md)) and **Settings** ([Settings](settings.md)).

Each row has a **...** button (or right-click the row) with the meeting's actions: see
[Meeting actions](meeting-actions.md).

## Where meetings come from

- **Your calendar.** The app asks Claude to read your Outlook calendar when it starts, every 30 minutes, and when you
  press Refresh calendar (or **Refresh calendar now** in the tray). It keeps the Teams meetings (those with a Teams
  join link) from 2 hours ago to the end of the next working day: on Monday to Thursday that is tomorrow, on Friday to
  Sunday it is Monday (public holidays aren't known). All-day and cancelled events are left out.
- **Your library.** Every meeting the app has captured, skipped, imported or written notes for has a folder in the
  library, and stays in the list for good unless you [delete](meeting-actions.md#delete) it.
- **Imports.** A `.vtt` transcript file, or past meetings fetched with [Import from Teams](importing.md).
- **Calls in your meeting chats.** A transcribed call in a meeting's chat that no meeting on your calendar accounts
  for, such as an ad-hoc call between a series' meetings, and a transcribed call in a 1:1 or group chat: see
  [below](#calls-in-your-meeting-chats).

If an event couldn't be read, or is in a time zone the app can't convert, the status line says so, for example
"Updated 14:00 · 1 event couldn't be read".

## Filtering the list

**Filter** (the funnel beside the search box, or Ctrl+Shift+F) opens a menu:

- **Show**: tick or untick Needs attention (any failure), In flight (in progress, awaiting or fetching a transcript,
  transcript ready, summarising), Summary ready, Upcoming and Skipped (skipped, Didn't happen and Not transcribed). Each shows how many meetings it holds.
- **Date**: Any time, Today, Last 7 days, Last 30 days, or Custom range... (two dates, Apply). The date limits Earlier
  meetings only; upcoming ones stay unless you untick Upcoming.
- **Series**: one Teams series. The row's **Show all in this series** sets the same filter.
- **Clear filters**.

Space ticks an item and keeps the menu open; Esc closes it. Each filter on shows a chip above the list ("Hidden:
Skipped", "Last 7 days", "Series: <subject>") with × to remove it, **Clear all** when two or more are on, and "n of
total" on the right. Search works within the filters. When nothing is left, the list says how many search matches
the filters hide and offers **Clear filters**.

The filters are saved and stay on after a restart. A saved series that no meeting has any more is dropped.

## Meeting states

Each row shows a coloured dot and a state:

| State | What it means | What happens next |
| --- | --- | --- |
| **Scheduled** | A Teams meeting that hasn't started. Its card reads "Captures when the call ends". | Fetched when it ends. |
| **In progress** | The call has started (seen in the meeting's chat, see below) and hasn't ended. | Fetched as soon as the call ends. |
| **Awaiting transcript** | The meeting has ended and the app is waiting for Teams to publish the transcript. | Checked again on the schedule below. The card says when, and how many checks are left. |
| **Fetching transcript** | A fetch is running right now. | Lands as one of the states below. |
| **Transcript ready** | A transcript is saved, no summary yet. | The summary starts on its own; or press **Run summary**. |
| **Summarising** | Claude is writing the summary. | Summary ready or Summary failed. |
| **Summary ready** | The summary is written and its citations checked. | Nothing: it's done. A notification says "Summary ready: 2 decisions, 3 actions." |
| **Summary failed** | Claude returned no valid summary (the card says why). | Press **Re-run summary** (or **Run summary**). |
| **No transcript** | Teams had no transcript after every check, and the app doesn't know why (transcription may have been off). | Nothing more on its own. Try again, import the transcript, or Skip it. |
| **Not transcribed** | The meeting's chat showed the call end without transcription ever starting. Its card reads "Transcription wasn't on during the call, so there's nothing to capture." Listed under Skipped, with a grey dot. | Nothing more on its own. If there is a transcript after all, Try again, or import it. |
| **Didn't happen** | The meeting's chat showed no call by 30 minutes after the scheduled end. Its card reads "The call never started, so there's nothing to capture." Listed under Skipped, with a grey dot. | Nothing more on its own. If the meeting did happen, Try again, or import the transcript. |
| **Not reachable** | Microsoft refused access to the transcript (403: you are not the organiser, or the organiser restricted downloads). | Nothing more on its own. Try again, or import the transcript. |
| **Capture failed** | Every attempt failed, or Teams sent something that isn't a transcript. The card gives the last reason in plain words. | Nothing more on its own. Try again, or import the transcript. |
| **Skipped** | You skipped it, or its series is excluded. Never fetched or summarised. | Nothing until you press **Unskip** (or **Include series**). |

## The automatic fetch schedule

When a Teams meeting ends, the app makes its folder (Awaiting transcript) and asks Claude to fetch the transcript.
If Teams has no transcript yet, or the attempt fails, it tries again **2, 10, 30 and 120 minutes after the meeting
ended**. Then:

- a transcript that arrives at any attempt is saved and summarised;
- still nothing after the last check: **No transcript**, or **Not transcribed** if the meeting's chat showed the call
  end without transcription starting;
- the meeting's chat (see below) shows no call by 30 minutes after the scheduled end: **Didn't happen** at once,
  with no more checks;
- the meeting's chat shows the call ended without transcription ever starting: **Not transcribed** at once, with no
  attempts;
- still failing after the last check: **Capture failed**;
- a 403 (access refused): **Not reachable** at once, with no more attempts;
- Teams sends a size-limit notice or something else that isn't a transcript: **Capture failed** at once, with a
  notification.

The schedule survives a restart. If a meeting ended while the app couldn't watch (it was closed, the laptop was asleep,
or Claude Code was signed out), it catches up:

- a meeting the calendar already had gets its attempt as soon as the app is back;
- after more than 2 hours without a good refresh, the next good one also searches the calendar back to 2 hours before
  the last good one (at most 7 days), and each meeting that ended in between gets an attempt;
- a meeting that ended less than 2 hours ago then keeps the rest of its schedule; an older one gets that one attempt.

If that catch-up search fails, or can't read some of the events it finds, the status line and a notification name
the days it covered, to bring in with
[Import from Teams](importing.md#import-from-teams). Meetings from more than 7 days before are left to it too.

![An Awaiting transcript card](images/awaiting-transcript.png)

When Teams saved the call as several transcripts, the parts are merged into one transcript on one timeline. If the
parts found stop more than 5 minutes before the call ended (seen in its chat), the app waits for the rest on the same
schedule, up to 30 minutes after the call ended, then saves what is there.

A transcript belongs to the meeting when it started from 30 minutes before the scheduled start to the scheduled end,
or was still running at the start however early it began. So a quick call just before the meeting (say 13:40 to 13:45
for a 14:00 meeting) is part of it: the Transcript tab shows it first, then a **Separate call** divider before the
meeting itself, and the summary says the meeting had separate sessions. A call that ended more than 30 minutes before
the start, or one after the meeting, isn't fetched; import it if you want it.

## The failure cards: Try again and Import transcript

![A No transcript card](images/no-transcript.png)

No transcript, Not reachable and Capture failed each show a card with the reason and two buttons. So do Didn't
happen and Not transcribed, in case there is a transcript after all:

- **Try again** runs one fetch attempt now. A transcript published late, or access granted since, can change the
  answer. The row reads "Fetching transcript" while it runs.
- **Import transcript** attaches a `.vtt` you downloaded from the meeting's Teams recap. You can also drop the file
  on the **Attach the transcript** strip below the card. See [Importing](importing.md#attach-a-transcript-to-a-meeting).

## The meeting chat: In progress, transcription off, and an early fetch

Teams posts small system events into a scheduled meeting's chat: the call started, transcription started, the call
ended. While a meeting is on, the app has Claude read the latest messages of that chat every 3 minutes, from 5
minutes before the scheduled start until the call ends (or 30 minutes after the scheduled end if no call started).
It uses only those system events.

- **In progress**: once the call has started, the meeting shows In progress instead of Scheduled, and keeps showing
  it, under Upcoming, while the call runs over its scheduled end (up to 2 hours past it). No fetch runs while the
  call is in progress: there is nothing to fetch yet.
- **Transcription off**: if, 5 minutes or more after the call started, transcription still hasn't started, you get
  one notification: "Transcription isn't on. Turn it on in Teams to capture this meeting." with a **Skip this
  meeting** button. The In progress card says the same. Turn transcription on in Teams and nothing more is said.
- **Early fetch**: when the call ends, the first fetch runs at once instead of waiting for the scheduled end, and the
  retries count from the real end. A call that runs over its scheduled end is fetched once its end is seen, the
  retries again counting from the real end. If the chat checks stop (two failed reads) or the call is still on 2 hours
  after the scheduled end, the meeting goes back to its usual schedule.
- **No transcription, no wait**: when the call ends and transcription never started, the meeting is Not transcribed
  at once and no fetch runs. Only when the chat was read from the call's start to its end with no gap over 6 minutes and
  only one call started; otherwise (the app was asleep, reads failed, everyone left and rejoined) it fetches as above,
  in case a transcript event was missed.

**Privacy.** The ordinary chat messages are passed over unread: their text is never parsed, stored, logged or
summarised. The app keeps only three times (call started, transcription started, call ended) in the meeting's
`meeting.json`.

**Cost.** Each chat check is a short Claude run, so a 30-minute meeting costs about 12 of them. Meetings that are
skipped, excluded or already captured are never checked. If a meeting's chat can't be read twice in a row, the app
stops checking it and the meeting keeps its scheduled behaviour.

## Calls in your meeting chats

A call started from a meeting's chat, away from its slot (an ad-hoc call between a series' meetings, a follow-up
after one, a call in the chat of a series that hasn't started yet), has no calendar event of its own. The app still
finds it:

- About once an hour, and when you press Refresh calendar, the refresh also lists your 25 most recently active Teams
  chats. A meeting chat with anything new since the last look has its latest messages read for call events, as above.
- Each call there that was transcribed, and that no meeting on your calendar accounts for, becomes a meeting of its
  own: named after the chat, dated at the call, its participants as attendees. Its row reads "ad-hoc call", and its
  page says "A call in the … chat, not on your calendar." It is fetched for the call's own times and summarised like
  any other meeting, and **Show all in this series**, Skip, Delete and Exclude series work on it as usual.
- A call from 30 minutes before a meeting's start, or one still running at the start, stays part of that meeting.
- Every transcribed call is captured, whether you joined it or not.
- **A call in a 1:1 or group chat** is found the same way, but Teams doesn't let the app fetch its transcript. It shows
  as **No transcript**, named after its recording ("Call with …"), and its card has **Open in Stream** in place of Try
  again: the call opens in your browser, where you can download its transcript as a `.vtt`. Then use **Import
  transcript**, or drop the file on the card, and it is summarised like any meeting. The link is the recording's,
  posted in the chat; when there is none, the card says to download the `.vtt` from the call's recap in Teams.

What it can't find:

- Calls before the app first looked at your chats: it starts from then, and doesn't bring in older calls.
- A call whose chat fell out of your 25 most recently active chats, or whose call events scrolled past that chat's
  latest 50 messages, before the app looked (for example, after days with the app closed).
- Ad-hoc calls in a channel: channel conversations aren't in the chat list. Download the `.vtt` from the call's
  recap and [import it](importing.md).

**Privacy.** The chat list gives the app each chat's id, type, topic, members and last-updated time; it passes through
the Claude run that asks for it, as any connector answer does. The app keeps only each meeting, 1:1 and group chat's id
and last-updated time, in `chat-cursors.json` in its settings folder, plus what a meeting it makes needs (the chat's
topic or the recording's name, the call's times and participants, and a 1:1 or group call's Stream link). Member lists
aren't kept. A chat with something new has its latest messages read for call events only, 1:1 and group chats
included; message text is never read, as above.

**Cost.** The chat list adds about $0.02 to a refresh, about $0.50 a day. A chat with something new costs one short
read; a captured meeting-chat call costs a fetch and a summary, like any meeting, and a 1:1 or group call its summary
once you import the transcript.

## When the library folder is missing

If the library folder can't be found or read (a drive unplugged, OneDrive not yet synced, the folder renamed), the
list is replaced by a red banner naming the path, with **Choose folder**. Until the folder is back or you choose
another, nothing is fetched, skipped, imported or refreshed, and nothing is written. The banner goes away on its own
when the folder comes back (the app checks when the window gets focus and every 30 seconds).
