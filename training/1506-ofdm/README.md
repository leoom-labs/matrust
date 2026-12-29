# Build an OFDM signal

Send video on 64 slow carriers and keep the echoes out.

[Watch the video](https://matrust.dev/course/1506-ofdm/) (1:27)

## Files

You begin with an empty folder. [finish](finish/) shows what you have at the end.

## Steps

1. **Echoes in the hall**

   The rover's camera needs a faster radio, and in the hall every wall sends an echo. With a short pause before each symbol, an echo may take a detour of 240 metres and does no harm. OFDM has that pause.

2. **64 carriers side by side**

   In Wireless Waveform Generator we switch on OFDM and take QAM 16 again, the same points as in the rover's radio. FFT length 64 means 64 slow carriers side by side, instead of one fast carrier.

3. **The prefix catches the echoes**

   Cyclic prefix 16 repeats the last 16 samples in front of every symbol. Echoes end in this part, and the symbol behind it stays clean.

4. **Generate it at a video rate**

   For video we go up to 80 million samples a second. We choose the Spectrum view, and Generate waveform builds the signal.

5. **A flat block in the spectrum**

   The signal is a flat block, 20 megahertz wide. The small gap in the middle is carrier 33, which we leave empty.

6. **High peaks are the price**

   This is the average power, but sometimes many carriers add up and make a high peak. PAPR compares that peak with the average. 9.9 decibels is almost 10 times the power, and the amplifier must have room for that.

7. **Keep the video signal**

   Export to workspace hands over the signal, with all the settings we made here, and ofdm.mat keeps both for the video link. There's the file.
