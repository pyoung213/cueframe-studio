# Reference speech

`reference.txt` holds passages with their exact text, one per line: `id|language|macOS voice|text`.
`cargo x stt-check` speaks them with macOS `say` (the audio is made on the machine and not kept
in the repository), transcribes them with the on-device recogniser, and checks the words and
their timing. The English passages are also joined, twice over, with 1.5 s pauses into one
recording longer than a 30-second window, so each passage's start time is known exactly.
