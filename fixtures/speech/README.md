# Reference speech

`reference.txt` holds passages with their exact text, one per line: `id|language|macOS voice|text`.
`cargo x stt-check` speaks them with macOS `say` (the audio is made on the machine and not kept
in the repository), transcribes them with the on-device recogniser, and checks the words and
their timing. The English passages are also joined, twice over, with 1.5 s pauses into one
recording longer than a 30-second window, so each passage's start time is known exactly.

`lj-speech.m4a` is a real recording for Studio's on-device test: 7.6 s of one person reading, from
the LJ Speech dataset (public domain), saved as 48 kbit/s AAC as if imported. Its words are "The
examination and testimony of the experts enabled the Commission to conclude that five shots may
have been fired".
