# Changelog

What changed in each release of ImmichCtrl for Linux, newest first. Every release on the [Releases page](https://github.com/VoidedKN0X/ImmichCtrl-Linux/releases) has the same notes, with the download and its SHA-256.

This file follows the release list in the app's AppStream metadata (`data/com.vknxworks.ImmichCtrl.metainfo.xml`), which is what GNOME Software shows.

## v1.0.41 (2027-01-02)

**Fixed**

- With the phone on its side and the keyboard open there is only a low strip left for the app. The field you type in now stays in sight there in more cases, also with very large text
- Settings, backup and the date of a photo: a number that can't be is now marked, and the app says what it can be. Before, the old number was kept without a word
- A number you typed is also saved when you close the page right after
- A finger that goes up or down over a number field scrolls the page and leaves the number alone. A tap on the field opens the on-screen keyboard
- A newer library for the connection with the phone's keyring, where the app keeps its keys

Tested on a PC with the phone's system and a made-up server: videos trimmed, saved on the phone and as new videos on the server, right and wrong numbers in Settings; 400 starts with and without a PIN. On a Fairphone 6: the update from 1.0.40 with a PIN, a wrong and the right PIN, five starts while locked. Not tried: a real Immich server.

## v1.0.40 (2027-01-01)

**Fixed:** **A wrong birthday keeps its window open.** A date that isn't right, like 1990-4-2, closed the window and what you had typed was lost. Now it's marked in red, and Save waits until it's right.

- Before settings are read from a file, the question names them in the phone's language.
- Partners without a name are shown with their e-mail address when you stop sharing.
- The card on the folders page is only as high as its rows.
- Long German words break where a syllable ends.


Tested on a PC in the phone's system with a stand-in server (birthdays right, wrong, emptied and in the future, the settings question, partners, folders, a damaged and a missing lock file, all pages in German with larger text, a login that stays after the update). On a Fairphone 6: the update from 1.0.39 with a PIN, a wrong and the right one, locked again when covered. Not tried: a real server.

## v1.0.39 (2026-12-31)

**Fixed:** **Videos no longer stop at a jump or at their end.** On the phone's video chip some videos stuck there; those now play without it, and "Loop videos" works for all of them.

- A video's own controls stand above the buttons at the bottom, which took every tap on them.
- Trimming an MKV: the piece ran for twice its length. A video whose sound or kind can't go into an MP4 says so, and nothing is saved.
- Number fields (videos to skip, uploads at the same time, photos per row, seconds per photo, cache, disk warning, hour and minute) keep their value when what you type is no number in their range. Before, it became the lowest one without a word: an emptied "Skip videos larger than" backed up every video.
- After "Restore settings" the page shows the restored choices.
- A photo or video opened with ImmichCtrl while it is locked leaves the cursor in the PIN field.
- The window to save a file could now and then end the app.
- A file read at the very moment it is saved for the first time no longer counts as damaged.

Tested on a PC with the phone's system and a made-up server: 34 kinds of video trimmed (H.264, HEVC, HDR, 4K, turned, changing speed, eight kinds of sound; MP4, MOV, MKV, WebM, AVI, 3GP), 25 pieces measured and nine refused with a message; every number field; a missing and a damaged lock file. On a Fairphone 6: seven kinds of video played (five past their end, two with a jump), five trimmed, and the update from 1.0.38 with a PIN. Not tried: a real server, videos from other phones, sound on the phone.

## v1.0.38 (2026-12-31)

**Fixed:** **Trimming a video works.** With sound it never finished before and could leave an empty file; without sound the new video got today's date. Now the piece keeps its pictures, sound, direction, date and place, begins at the last whole picture before the start and may end a few pictures late. A piece of an archived or locked video stays archived or locked. If a video can't be cut, the app says so and leaves nothing behind. On its side the phone shows the whole trim panel: its content scrolls, and a finger that moves up or down over it no longer changes the times. In very large text a message at the bottom no longer breaks a word where the whole word has room. Tested on a PC with the phone's system and a made-up server: H.264 and HEVC, 10-bit HDR, turned to the left and to the right, with changing speed, with and without sound, the pieces compared picture by picture with the original; the pages at 360 pixels wide in German and French, in normal and larger text. On a Fairphone 6: a turned video, HEVC and 10-bit HDR, cut and the piece played to its end, and the update from 1.0.37 with a PIN. Not tried: a real server and videos from other phones.

## v1.0.37 (2026-12-31)

**Fixed: type your PIN straight away.** When ImmichCtrl opens locked, the cursor now stands in the PIN field. Before, you had to tap the field first.

**Corrected: the privacy text in the settings.** It called the map pictures your own server's. They come from OpenStreetMap, when maps are on, and the text now says so. What the app connects to hasn't changed.

Checked on a PC with the phone's system and made-up data: 20 locked starts with the PIN typed without a tap, also after a wrong PIN, after locking again and during the wait after five wrong PINs; the settings page in English, Dutch, German and French on a screen of 360 points, also at 1.3 and 2 times the text size. On a Fairphone 6: updated from the last version with an app PIN, a wrong and the right PIN, locked starts, the settings page. Not tried: a real finger on the screen.

## v1.0.36 (2026-12-30)

**Fixed: "Forgot PIN?" asks the keyring first.** When the keyring stayed shut, ImmichCtrl had already deleted your sign-in and what it keeps on this phone, although the app lock stayed on. Now nothing is erased until the keyring is open.

**Fixed: after too many wrong PINs** an old "Wrong PIN" no longer stays below the field while you wait.

**Better: large text.** Sheets are no wider than the screen, and the hints in text fields fit on a narrow screen and at a large text size. The day under a duplicate photo is no longer cut.

Tested on a Fairphone 6: updating over 1.0.35 with an app PIN, a wrong and a right PIN, five starts from the lock page, and large text. The keyring's question was tried in the same system on a PC, with a made-up server and a password typed after 25 seconds. Not tried: turning the phone itself, a real finger on the screen, and a server on the internet.

## v1.0.35 (2026-12-30)

**Fixed:** when an account's sign-in was missing on the phone, ImmichCtrl deleted what it kept for that account: offline albums and the note of what was backed up. Now only signing out yourself, or removing the account, deletes them. ImmichCtrl says that the sign-in is missing, fills in the server's address, and uses everything again once you sign in. Your photos on the server were never touched.

**New:** accounts whose sign-in is gone are listed on the sign-in page and under Servers and accounts, where you can remove them.

**Fixed:** a PIN typed while the phone asks for the keyring's password now says "Waiting for the keyring", and ImmichCtrl opens by itself after the answer.

**Fixed:** the Tags page could stay empty when it was opened right at the start.

**Better with large text:** whole file names under Duplicates, and the sign-in page is no longer cut off. A partner without a name is shown by e-mail address.

Checked on a PC with the phone's system, a stand-in for an Immich 4 server and made-up photos: the sign-in taken out of the keyring with an offline album on the phone, then signed in again as the same person and as somebody else, the account removed, and "Forgot PIN?" (all of it is gone then, also after a restart); signing out while the keyring refuses the change (nothing is deleted); the app lock with a late keyring; 18 pages with normal and large text and with very long names; 400 starts one after another, half of them with the app lock on and half on one processor core. On a Fairphone 6: updated over 1.0.34 with an app PIN, an account, an offline album and a backup note. All three were there after the update and after five more starts, and nothing was uploaded by itself. Not tried: a real Immich server, a real finger on the screen.

## v1.0.34 (2026-12-30)

**Better:** When the server can't be reached while your kept photos still show, that is now said: once, and again only after the server had answered in between. The app lock's page keeps the PIN field and its message in sight, also with the phone on its side. When "Forgot PIN?" isn't confirmed, the page says that nothing was deleted.

Places says when there is nothing to show, Folders scrolls and no longer says "Nothing here yet" below its folders, and the Photos tab has its own symbol. At large text the Library shows one tile per row, and the names of people, albums and pages go on in a second line. In German your device is called "Telefon" everywhere.

JPEG XL pictures are no longer opened: a damaged one could keep the system's picture reader busy for ever and stop the app from answering.

Tested on a Fairphone 6: updating over 1.0.33 with an app PIN and unlocking. The rest was seen in the same system on a PC, with a made-up server. Turning the phone itself and a finger on the screen were not tried.

## v1.0.33 (2026-12-29)

Moving the map of your photos to the right with one finger moves the map, also with a quick drag. Before, a quick drag could close the page. From the left edge of the screen the swipe still goes back.

People, Places, Tags, Duplicates, Shared links and Partners say why they are empty when the server can't be reached. Before, there was a short message and then an empty page.

A sign-in page that something in front of your server shows, such as a proxy, is no longer reported as "Your sign-in has expired".

Checked on a PC with the phone's system, a made-up server and a stand-in for the touch screen: moving and zooming the map, swiping back from the edge, the six pages without a server and with the server back, zooming photos in and out with two fingers, also photos that are only on the phone, typing in low windows at normal and twice the text size, and 100 starts in a row. Checked on a Fairphone 6, also with a made-up server: the update from 1.0.32 with an app PIN, a wrong PIN, moving the map, and Tags without a server. Not tried: a real finger.

## v1.0.32 (2026-12-29)

Swiping to the right in a photo shows the previous photo, also with a quick swipe and for photos that are only on the phone. Before, a quick swipe closed the photo. On the first photo, and from the edge of the screen, the swipe still goes back.

A memory on the Photos page plays only when you tap it. Before, a finger that moved up or down over it played it too.

Checked on a PC with the phone's system, a made-up server and a stand-in for the touch screen: next, previous, the first and the last photo, a video, zooming with two fingers and with a double tap, moving a zoomed photo, holding a photo, pulling down to refresh, photos that are only on the phone, typing in low windows at normal and twice the text size, and 100 starts in a row. Checked on a Fairphone 6, also with a made-up server: the update from 1.0.31 with an app PIN, a wrong PIN, the next and the previous photo, a zoomed photo and a memory. Not tried: a real finger.

## v1.0.31 (2026-12-29)

Holding a photo that is only half in sight, in the lowest or the top row, selects it. Before, the list moved a little and letting go opened the photo, or nothing happened. This goes for Photos, albums and every other page with photos from the server. The same for a face in People.

Checked on a PC with the phone's system and a made-up Immich server: holding and tapping half-hidden photos in Photos and in an album, at normal and twice the text size, selecting more photos with taps, moving a selection to the trash (exactly those photos went), going back to the same place, all pages upright, on their side and in low windows, and 100 starts in a row. Checked on a Fairphone 6, also with a made-up server: the update from 1.0.30 with an app PIN, changing the PIN, and holding half-hidden photos. Not tried: a real Immich server, a real finger on the fingerprint reader, and turning the phone itself.

## v1.0.30 (2026-12-29)

**Fixed:** Resolving duplicates now asks first when the trash of your server is off, because the copies are then deleted for good, and the question gives the right number of photos. Before each question about deleting, ImmichCtrl asks your server whether its trash is on, so the question is also right when the trash was switched off while the app was open. Without an answer it says so and deletes nothing.

**Better:** Typing with the phone on its side: when the keyboard leaves only a low strip of the window, the search, a comment and the other fields stay in sight with the cursor; the tab bar and the search's filters step aside meanwhile. The description of a photo follows the line you type. When you turn the phone, the rows of photos follow the width of the window. With large text, buttons and short messages are shown whole.

Found by testing on a PC with the phone's system; what a server does with its trash off was found by reading. Checked on the PC with a made-up Immich: deleting and duplicates with the trash on, off and switched off meanwhile, a server that answers slowly or not at all, typing in windows as low as the keyboard leaves, at normal and twice the text size, a description of 40 lines, read-only mode, all pages upright and sideways, and 100 starts in a row. Checked on a Fairphone 6, also with a made-up Immich: the update from 1.0.29 with an app PIN and a stand-in for the fingerprint reader, a wrong PIN, changing the PIN, and deleting a photo with the trash on (and Undo) and switched off meanwhile. Not tried: a real server, a real finger, and turning the phone itself.

## v1.0.29 (2026-12-28)

**Better:** The PIN of the app lock and your sign-ins are kept more carefully. When the phone's storage is full or its keyring doesn't take something new, ImmichCtrl says so and what was there keeps working. They also stay when the phone's keyring service, gnome-keyring, is replaced by its successor oo7. A rare case in which the app wouldn't have opened is gone; it was found by reading the code and never seen in ImmichCtrl.

Read-only mode now covers more: comments, likes and offline copies of an album, and the You page with its settings, are closed too. Leaving the mode asks first, and asks for the PIN when the app lock is on.

Held sideways, the Photos page shows photos instead of only its heading and memories. A long description of a photo keeps its last lines when you turn the phone. With large text, long answers and lines are shown whole.

Found by testing on a PC with the phone's system, and checked there against a stand-in server: a full storage, the change of keyring service, "Forgot PIN?", an offline album after the update and after the change of keyring service, read-only mode, 100 starts in a row, and all pages at twice the text size, upright and sideways. Checked on a Fairphone 6 with a stand-in server: the update from 1.0.28 with an app PIN and a stand-in for the fingerprint reader, a wrong PIN, changing the PIN, and deleting a photo and undoing it. Not tried: a real finger.

## v1.0.28 (2026-12-28)

**Better:** The message with "Undo", after you archive photos or move them to the trash, shows its text and its button whole. The button goes under the text when both don't fit beside each other: with longer messages, in Dutch and German, and with large text. Before, it could be shortened to "Rückgä…". With large text, questions such as "Move to the trash?" show their buttons whole too, on two lines when needed.

Tried with a stand-in server, never with a real one: on a PC with the phone's system and on a Fairphone 6, also the update from 1.0.27 with an app PIN.

## v1.0.27 (2026-12-27)

**New:** large files go up in parts (Immich 4, from 32 MB on). After a lost connection, or when ImmichCtrl was closed, the next backup goes on where it stopped instead of starting over. A file counts as backed up only when the server says that it has it.

- Share a person with other users of your server, who may view, edit, or edit and share; and stop it again (Immich 3.3 or newer, in the person's menu).
- "Recognise faces together", on the People page: a group whose photos are looked through for the same faces. Invite others, join, decline or leave (Immich 3.2 or newer).
- "Video quality" in Settings: videos play in the size you choose, 480p to 2160p, for a slow connection. Only shown when your server makes smaller sizes (Immich 4, real-time transcoding turned on there).
- Changing the date of a photo: the calendar shows its days in your language and goes back by month or by year.

Better:

- Leaving Settings while it asked for your finger could still turn fingerprint unlock on. (1.0.26 has this fault. Seen on a PC with the phone's system and a stand-in fingerprint reader.)
- A new API key that you copy leaves the clipboard after a minute, and clipboard managers are asked not to keep it.
- Opening the same video twice quickly no longer damages the copy kept on the phone, and what a closed ImmichCtrl left half fetched is removed at the next start. (Found by reading the code.)
- Buttons with long German and French texts wrap with very large text, and the sign-in page fits the screen again.
- A screen reader says what the account button is, not only its letter.
- French empty pages show an apostrophe again instead of a piece of code, and one item is called "1 item", not "1 items".
- Photos that are only on this phone: GIF, WebP and HEIC open instead of an empty page, a photo that was taken sideways stands upright, and one that can't be shown says so.
- The pages with this phone's own photos keep only the pictures near the screen in memory, and have no limit to how many they list. A build of 1.0.26 ran out of memory at 3 GB with 3000 made-up photos, on a PC with the phone's system, when ImmichCtrl was used without a server; this version used at most 546 MB.
- A message about something that didn't work is shown on the open sheet. Before, it stood behind it: a like, a comment, a role or an edit that the server refused looked as if nothing had happened.
- The photo editor starts from the edits a photo already has. Before, saving replaced them, going by the code: an earlier crop or turn was gone. A crop now counts from the original photo, also when it was taken upright. When a photo or its edits can't be loaded, nothing can be changed.
- Backup says when photos are on the server but not in their album, and why. "Reorganise into albums" tries again.
- Edit, Trim, Filters and Tags fit the screen with very large text.
- A double tap zooms in on the place you tap, not on the top left corner. Photos in "On this device" can be zoomed too.
- Opening a photo with ImmichCtrl while the app was closed shows the photo, not "Sign in to upload to Immich".
- A picture that says it is larger than 110 megapixels isn't opened any more: the profile picture, the original while you zoom in, a photo that is only on this phone, and "Copy" for a picture. A small file can claim any size, and opening it could take all of the phone's memory, going by the code.

Tried with a stand-in server, never with a real account. On a PC with the phone's system: servers 2.7.5, 3.4.3 and 4, every page in four languages, and very large text in German and French. On a Fairphone 6: a 90 MB upload in three parts, one that was closed halfway and went on, "Free up space", sharing and groups, the photo editor, the video sizes, 3000 photos to the end and back, zoom with a double tap, the app lock, and the update from 1.0.26 with a PIN. Not tried: zoom with two fingers, a real finger on the reader, and an upload in parts with the screen off.

## v1.0.26 (2026-12-26)

New, as far as your server has it:

- Keep a memory: tap the bookmark while it plays. "Kept memories" in Library shows them all.
- An album's photos on the map: "Show on the map" in its menu (Immich 3 or newer, with "Show maps" on).
- A shared album says who added how many photos.
- Edited photos at backup: a photo you changed after its backup goes on top of its first version instead of next to it. Off until you turn it on in the backup settings.

Better:

- When the server refuses your sign-in, ImmichCtrl says so at the top of Photos, Search and Library, with a button to sign in again. It no longer sends the same sign-in over and over by itself, because some servers block you after a few tries. A sign-in page of a proxy or a VPN in between doesn't count as a refusal: it goes on trying by itself.
- The date of the last backup is in the app's language, and pages no longer run off the screen with very large text in German and French.
- The place in a long list stays when you archive a photo or undo it.
- The corners of a long message no longer cut into its words.
- Settings and other files you save are written whole: when that fails, the file from before stays. (Found by reading the code.)

Security: the app remembers which fingers were there when you turned on the fingerprint. When one is added or removed, only the PIN opens the app until you turn the fingerprint on again, and the locked folder asks for its own PIN once. After this update the app asks for its PIN once, and the locked folder for its own PIN once; then the finger works again.

Tried on a Fairphone 6 with a stand-in server as Immich 4 and a stand-in fingerprint reader, with the update from 1.0.25; the PIN, the sign-in and the settings stay. German and French at double text size on a PC with the phone's system. Not tried with a real finger or a real Immich server.

## v1.0.25 (2026-12-26)

New, as far as your server has it:

- Search shows more and more results as you scroll, also past the first pages, and can be narrowed down by tag, rating and lens.
- "Similar photos" in a photo's menu, when smart search is on.
- Undo after archiving or moving to the trash. Copies on this phone come back too.
- Tags on several photos at once, on and off, and renaming a tag (Immich 3.2 or newer).
- Pinned albums (Immich 4). In a shared album the app says first that the pin is for everybody.
- Sign in with a passkey, and your passkeys under your account (Immich 4). It happens on your server's own page in your browser, so the server needs an https address with a name. Not tried with a real passkey.

Better:

- Right after a backup, Photos still marked the new photos as not backed up, and deleting one said it would be gone for good. Both are right now, also for photos you had selected before the backup ended.
- "Archived 2 items" also counted photos that are only on this phone and weren't archived.

Security: with the locked folder open, its photos could show up in a search that includes archived ones and on a city's page. They don't any more. Found by reading the code; on a phone only the search was tried.

Tried on a phone with a stand-in server: Immich 4.0, and the search also as 2.7, 3.1 and 3.4.

## v1.0.24 (2026-12-26)

Turning on "Unlock with fingerprint" asks for the app's PIN first now, so that nobody else can add a finger as a way in while your phone is open. The switch shows only while the app lock is on, and a new lock starts without the fingerprint.

Tried with a stand-in reader, not with a real finger.

## v1.0.23 (2026-12-26)

Changing the app's PIN and turning the lock off ask for the PIN on their own page, with the same wait after wrong tries as the lock screen; the wait goes on counting when you leave the page. If the lock comes on while the question is open, nothing is changed.

Tried on a phone, with the update from the version before: the PIN, the sign-in and the locked folder's PIN stay. The fingerprint was tried with a stand-in reader, not with a real one.

## v1.0.22 (2026-12-26)

When some photos couldn't be uploaded, the cloud button in Photos and the line above it still said that the backup is on. Now the button turns into a red cloud with an exclamation mark, and the line says how many couldn't be uploaded, or that the backup isn't complete. On a phone this also showed after closing and opening the app, and went away once the photos were uploaded, by "Back up now" or by picking a photo and uploading it. Backup names one of the files with the server's reason, as before.

Turning automatic backup off shows in Photos straight away.

While the backup of another account runs, the Backup page says so and doesn't show its progress as this account's. (Found by reading the code; not tried on a phone.)

A change only counts as made when the answer comes from Immich. A sign-in page of a proxy or a Wi-Fi network in between was taken for a yes (found by reading the code); now ImmichCtrl says that the answer wasn't understood, and shows the photo as it was. Tried on a phone against a stand-in server with the answers of Immich 3 and 4: marking a photo as a favourite, taking that back, and moving a photo to the trash. All other changes use the same check, going by the code and its tests. Such a page is no longer taken for a photo or a video either (a test in the code). Not tried with a real Immich server.

## v1.0.21 (2026-12-25)

**New:** ImmichCtrl works with Immich 4. On a server with Immich 4, changes to photos (favourite, archive, date, place, description, stars), people, stacks and API keys were refused, and so was leaving a shared album. They are now sent the way your server's version wants them, also when the server is updated while ImmichCtrl is open or does not tell its version. A text the server leaves empty, such as an album's description, no longer costs the whole list. "On this day" shows memories again from Immich 3.1 on. A server newer than Immich 4 gets a calm note on the You page and is treated like Immich 4. When the server refuses something, the message says what was wrong, if the server tells. Tested on a phone with a stand-in made from Immich's public descriptions of 3.4 and 4.0, not with a real Immich 4: backup and albums, the changes above, link options, album descriptions, and deleting a photo while the server is away. Not tried on the phone: "Check everything again" in Backup. Every call the app makes was also checked against the lists of calls for Immich 2.7, 3.4 and 4.0. Not in the app yet: Immich 4's passkeys and pinned albums.

## v1.0.20 (2026-12-25)

**Fixed:** The Backup page now says when photos or videos couldn't be backed up. Until now a backup whose uploads failed ended with "Last checked at" and a full bar, as if all was well. Now it says how many couldn't be uploaded and why, also after closing ImmichCtrl, until they are on the server. A folder that can't be opened is named too. Tried on a phone against a stand-in server: uploads the server sends on to another address, no server, a folder without access, and then a good backup. Pictures the server hadn't taken weren't offered under "Free up space". Going by the code and its tests only: a full server, a file the server doesn't take or has in its trash, a backup that was cut off, and videos that wait for Wi-Fi. Not tried: deleting a photo while the server is away. On a server with Immich 4, some changes, such as favourites, don't work yet; 1.0.21 will bring that.

## v1.0.19 (2026-12-25)

**Fixed:** If the server answers a change or an upload by sending the app to another page, it no longer counts as done: you get a message that says so. The phone gives a short vibration on tabs, on a wrong PIN and when you hold a photo, as in the Android app.

## v1.0.18 (2026-12-25)

The app lock now covers the whole window, also open menus and dialogs. A video used to keep playing (picture and sound) behind the lock and behind another app: it now pauses and goes on when you're back; nothing of it was saved or shown to anyone. A settings, lock or backup file that is there but damaged is no longer taken for empty: ImmichCtrl keeps the damaged file, tells you once, and the app lock stays on with your own PIN. With a damaged backup list, "Free up space" doesn't remove anything until you tap "Check everything again" in Backup. Turning the lock off now needs an answer from the phone's keyring; without one the lock stays on and ImmichCtrl says why. "Change app PIN" only shows while the lock is on. Long menu entries no longer run out of the screen.

## v1.0.17 (2026-12-24)

Signing out now really removes everything of that account from the phone (month lists, thumbnails, previews, offline albums), and every account keeps its own things apart, also what older versions left behind. When the phone keyring does not answer, ImmichCtrl says so and goes on by itself, instead of calling your PIN wrong or showing the sign-in page. The wait after wrong PINs counts down correctly after a restart. The small map in a photo's details has its own switch in Settings.

## v1.0.16 (2026-12-24)

**New:** much more of what the Android app can do. Select photos to share, save, tag, stack, archive (and take back) or put them in the locked folder; edit description and stars; resolve duplicates; leave albums, change roles and the cover; add or stop partners; free up space for photos your server really has; and pull down to refresh.

## v1.0.15 (2026-12-23)

"Forgot PIN?" now erases everything ImmichCtrl keeps on this phone (accounts, offline albums, cached photos, backup history, settings) and says exactly what goes; the server is told when it can be reached, and cut off halfway it finishes at the next start. Your photos stay.

## v1.0.14 (2026-12-23)

Unlocking with your fingerprint now says to touch the sensor and tells you when the finger wasn't recognised. You can always enter your PIN meanwhile. The locked folder says it too.

## v1.0.13 (2026-12-23)

ImmichCtrl opens faster and uses far less memory, data and battery: it only fetches the thumbnails near what you see. The buttons in the photo viewer are readable in the light theme, and the People page is tidy again.

## v1.0.12 (2026-12-22)

Scrolling through photos no longer stutters twice a second. The API keys page no longer shows keys twice after making one, a home address without http:// works, and problems with the server are told in plain words in every language.

## v1.0.11 (2026-12-22)

The album menu, the photo menu, album sorting and the API key permissions now show in Dutch, French and German too. Photos run behind the tab bar instead of stopping above it.

## v1.0.10 (2026-12-22)

Messages about a failed connection or a file that cannot be read or written no longer show the system's own text such as "Connection refused (os error 111)": they say what happened in plain words, in English, Dutch, French and German.

## v1.0.9 (2026-12-22)

"Free up space" now only offers files the server confirmed it has (and not in its trash) and that haven't changed since: a file the server had refused could be offered before. "Show maps" is off for new installations (your setting is kept). Tapping the tab you are on scrolls back to the top; messages at the bottom wrap instead of being cut off.

## v1.0.8 (2026-12-18)

The app lock is much harder to guess now: 6 digits at least, with a waiting time after wrong tries, and the app locks when the phone's screen locks. Your current PIN still opens the app; if it is shorter than 6 digits you are asked once to choose a new one. Your account and photos are untouched.

## v1.0.7 (2026-12-16)

Final review on a real phone: layout and text fixes (labels no longer cut off, in all four languages), lower idle CPU use where found, and screenshots for GNOME Software. Details in the commits.

## v1.0.6 (2026-12-15)

The floating tab bar sits lower: 12 px above the bottom edge instead of higher up, with lists, mini player, buttons and toasts moved along.

## v1.0.5 (2026-12-15)

Full review: memory leaks fixed, lower idle battery use, smoother scrolling with the Android blur, text grows with the system text size, no keyboard popping up on page open, a "Run in the background" switch where the app can run in the background, translations and dates in your language, and many smaller look and stability fixes.

## v1.0.4 (2026-12-14)

Screens line up with the Android app: content and top bars 20 px from both edges, no doubled top bar padding.

## v1.0.3 (2026-12-14)

The Ctrl Tonal look of the Android app 0.20: colours from one tone (colour from the system accent by default), floating tab bar, new top bars with the backup button, new You page, cards and switches, the one-year memory easter egg, new app icon, system fonts. Theme names and Library tiles are now translated.

## v1.0.2 (2026-12-14)

Missing icons (favourite, tags, filter, merge, offline) are now bundled; the Library grid no longer gets cut off on the right; Recently added and Trash are translated.

## v1.0.1 (2026-12-13)

The app could make two encryption keys at once and lose data sealed with the first.

## v1.0.0 (2026-12-13)

First release.
