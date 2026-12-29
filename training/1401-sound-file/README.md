# Read and look at a sound file

Find a knock in a recording, and see how high it sounds.

[Watch the video](https://matrust.dev/course/1401-sound-file/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The rover has a new noise**

   One of the rover's bearings seemed worn, and now something knocks. This file is the recording. You'd hear a deep hum, a little hiss, and a knock about three times a second.

2. **Read the file with audioread**

   The function audioread turns the file into numbers. The second result, fs, is the sample rate. Every second of this sound is 16000 numbers.

3. **Plot the sound**

   Give every number its time, and plot it like any other log, all six seconds of it. The hum fills the middle, and the peaks that stick out are the knocks.

4. **Cut the sound into short pieces**

   Now you know when it knocks, but not how high it sounds. So we call spectrogram with pieces of 256 numbers. That's 16 thousandths of a second, short enough for one knock.

5. **Draw the pieces as a picture**

   Every piece becomes one column of an image. The hum is far stronger than the rest, and log10 keeps the weak tones visible next to it.

6. **The knock has its own place**

   Down here, below 400 Hz, is the motor. The knock is this row of yellow spots, up at 2300 Hz. With so much room between them, we can pull the two apart.

7. **Keep one second to work with**

   One second holds three knocks, and that's enough for the next steps. We save it together with its sample rate, so everyone who opens the file knows how long a second is.
