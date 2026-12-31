# Using YapYap

Hold a shortcut, talk, let go. Your words appear where your cursor is.

The shortcut is `Ctrl+Alt+D` on Windows and `Option+D` on a Mac, so one hand is enough. You can change it under **Settings › General**. If you used YapYap before version 0.3, you keep the keys you had (`Ctrl+Alt+F8`, or `Control+Option+F8` on a Mac, if you never changed them).

Other apps don't get these keys while YapYap is open. If you choose an F key and your Mac's F keys control brightness and sound, hold `Fn` as well.

## Set up once

The first time YapYap opens, it leads you through this:

1. **Add your OpenAI key.** Paste it and choose **Save**. YapYap asks OpenAI whether the key works and only keeps it if it does. **Where do I get a key?** opens the right page. If you're offline, the key is saved and checked later.
2. **Allow the microphone.** It's only on while you talk.
3. **Let YapYap type in other apps** (Mac only). The button opens the right page in System Settings, with a small card next to it. YapYap uses this permission to paste your words and to learn from your corrections.
   - **Up to macOS 27.2:** drag YapYap from the card into the list, and approve with Touch ID or your password. If YapYap is in the list already, turn it on. If it's on and YapYap still can't type, select it, remove it with **−**, then drag it in again.
   - **From macOS 27.3:** the card lists the steps. Click **+**, then **Choose App…**, and drag YapYap from the card into the window that opens. Then choose **Override System Protections**. macOS warns you about everything this allows.
4. **Try it.** Say something and watch it appear. Then choose **Start using YapYap**, or just close the window.

Closing the window never quits YapYap. It stays in the tray (Windows) or menu bar (Mac), and the shortcut keeps working.

## Talk

1. Click where the words should go.
2. Hold the shortcut and talk. A small bar at the bottom of the screen moves with your voice and shows the words as they are recognized.
3. Let go. A tick means your words are in.

Good to know:

- **Esc** cancels while you talk, for three seconds after you let go, and for three seconds after you choose **Try again** (keeping your recordings safe). The rest of the time Esc belongs to your other apps.
- **You don't have to wait.** Start the next dictation right away. Words arrive in the order you said them, with a space in between.
- **One recording can last about four minutes** with most microphones. After that, or if your microphone disconnects, YapYap stops by itself and says so. Let go, and it pastes what it has.
- **Rather not hold the keys?** Under **Settings › General**, set **How to talk** to **Tap**: press once to start, again to stop.
- **In YapYap's own window** the words go into the text box you're in, or just into the list.

### When the words can't be pasted

YapYap pastes only where you started talking. If you clicked somewhere else meanwhile, moved the cursor, or no text box was selected, it says so instead of guessing. **Click a text box and tap the shortcut**, and the words go there. They also stay in the YapYap window, marked **Not pasted**.

If you started without a text box and click into one before you finish, YapYap uses that one.

### Your clipboard

The words pass through the clipboard. A quarter of a second later, YapYap puts back what you had copied, including pictures and files. If you copied something new in that moment, it stays. The dictated words are marked as temporary, so they don't show up in the Windows clipboard history or in most Mac clipboard managers, and your other devices don't get them. In rare cases, such as a copied picture of several hundred megabytes, the old contents can't be put back. The words are pasted anyway, and YapYap tells you.

## The window

It shows your last ten dictations. **Copy** copies one. If the words were tidied, **Show original** shows what you actually said. YapYap forgets the list when you quit.

If something needs you, such as a key OpenAI turned down or a microphone that isn't allowed, the headline says what it is and the button below fixes it.

### When OpenAI can't finish a dictation

**Your recording is safe.** It stays in YapYap's memory until you're done with it, and the shortcut keeps working for new dictations.

- **Try again** finishes it. So does adding a working key, if the key was the problem.
- When it says **Your words are ready**, click a text box and tap the shortcut.
- You can play the recording, or save it in your Downloads folder. A saved file stays there until you delete it.
- **Discard recording** deletes it for good. It asks first.
- If an answer or **Try again** takes longer than 12 seconds, **Stop waiting** gives up but keeps the recording.

Recordings and words exist only in memory. If you quit with something unfinished, YapYap asks first. If your computer crashes, they are lost.

## Settings

### General

- **OpenAI key** — replace or remove it. It's stored in Windows Credential Manager or the macOS Keychain.
- **Microphone** — pick one, or leave the system default. **Test** listens for a moment and tells you if it hears you.
- **Shortcut** — choose **Change** and press the new keys. If another app already uses them, YapYap tells you and keeps the old ones.
- **How to talk** — **Hold** or **Tap**.
- **Open when I sign in** — YapYap starts with your computer, without opening its window.

### Dictation

- **Show words while I talk** — the live words in the bar while you speak. Also keeps background noise from turning into words.
- **Tidy up what I say** — fixes punctuation, drops "um" and repeated words, and keeps only the corrected version when you correct yourself. Numbers, names, links and file names stay as you said them. When this is off, YapYap uses the live words as they are (or the full recording as transcribed, if **Double-check the full recording** is set to **Always**).
- **Double-check the full recording** — sends the whole recording once more after you let go:
  - **Never** — fastest. Skips the full recording. If the first result fails, the recording is kept, and **Try again** sends it.
  - **When needed** — only when the first result is missing or fails.
  - **Always** — transcribes the full recording every time. A little slower.
- **Match the app I'm in** — casual in chat, exact in code. OpenAI is told only the kind of app (code editor, terminal, coding assistant, chat, email or document), never its name or window title. In code editors, terminals and coding assistants, YapYap also sends a built-in list of common programming terms after your own vocabulary and any on-screen words.
- **Use words on my screen** — on by default, and separate from **Match the app I'm in**. When you start dictating, YapYap reads the text in the window you're in, on your device, and picks up to 40 unusual single words (names, identifiers, file names, acronyms) to send to OpenAI as spelling hints. The rest of the text stays on your device. In text that isn't English it picks less: mostly identifiers, file names and acronyms. It skips browser tabs, address bars and toolbars, password fields, password managers and other private apps, and YapYap itself. YapYap leaves out anything that looks like a password, key or email address, but it can't recognise every one. The words are kept in memory for that dictation only, and dropped when it's done, when a retry succeeds or when you discard it. Turning the switch off stops running reads and drops the words. On a Mac it works only if Accessibility is already allowed, and it never asks. Some apps built with Chromium or Electron keep accessibility on until restarted, which may use a little more memory. On a Mac, YapYap also turns it on to find the text box to paste into, even with this switch off.

**What YapYap sends to OpenAI** sums this up in the app.

### Vocabulary

Add names and words YapYap should get right. They are sent to OpenAI as spelling hints.

With **Learn from my corrections** on, YapYap looks at the text box it just pasted into for up to a minute. If you change a word it misheard, like "tari" to "Tauri", the overlay shows what it learned. After you fix the same word twice, YapYap corrects it by itself. It only learns from small changes that sound like the original, so rewriting a sentence teaches it nothing. What it reads never leaves your computer and isn't saved, except for the learned word pairs. Password fields and password managers are never read. It works in most apps, but not in some terminals and games.

**Forget** removes a learned word. The list is stored in a file in YapYap's app data folder on this computer.

### Advanced

- **Last dictation** — how long each step took.
- **Troubleshooting** — **Test a paste** puts a short line into any text box you click, without recording. **What happened lately** is a list to copy into a bug report. It never includes what you said.
- **Version** — **Check now** looks for an update.

## Updates

YapYap looks for an update each time it opens and installs it by itself, never while you're dictating or while a recording is waiting for you. If an update is ready later on, the window offers **Restart to update**.

## Quit

Choose **Quit YapYap** from the tray or menu bar icon.
