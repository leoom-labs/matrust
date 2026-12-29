# Build a radio waveform

Turn random bits into a radio signal, see its points and its width.

[Watch the video](https://matrust.dev/course/1503-radio-waveform/) (1:13)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **From the numbers to a signal**

   QAM 16 fits the rover's radio, so now we build the signal itself. These are the numbers we chose for the link. An app turns them into a waveform, the signal that goes to the antenna.

2. **QAM with 16 points**

   In Wireless Waveform Generator we pick QAM, the same as in the last two lessons, and order 16, as it stands in link.m. 256 symbols are enough for a first look.

3. **Samples make the pulses**

   Every symbol lasts for 4 samples, and the radio sends a million samples a second.

4. **Generate the waveform**

   Generate waveform builds it from random bits, and we get 1024 samples. That's 4 for each of the 256 symbols.

5. **Constellation shows the points**

   Constellation shows where the symbols sit. There are 16 points, and each one stands for 4 bits. Clean points like these are what the receiver hopes for.

6. **Spectrum shows the width**

   Spectrum shows how wide the signal is. Most of the power is in the middle, but these side lobes reach into other channels. We repair that later.

7. **Keep the waveform**

   Export sends it to the Workspace, and waveform.mat keeps it with all its settings. There's our signal.
