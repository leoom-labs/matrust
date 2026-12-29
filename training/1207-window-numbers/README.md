# Read the numbers of a window

Read heights correctly, and put a window into your own code.

[Watch the video](https://matrust.dev/course/1207-window-numbers/) (1:31)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A window changes what you read**

   A window keeps strong tones from leaking, but it also changes heights and widths. The Window Designer tells you by how much, so we can put it right.

2. **Choose the type and the length**

   We take a Hann window. It has to be as long as the piece you measure. For a quarter of a second that's 250 samples.

3. **Coherent gain: the height of a tone**

   Fading in and out costs height. The coherent gain says how much is left, here about a half. If you don't correct that, the motor reads 0.4 and not 0.8.

4. **ENBW: how much noise you collect**

   ENBW is the noise bandwidth. One and a half means that each point of the spectrum picks up noise from one and a half steps. Without a window that number is one.

5. **Width and side lobes**

   The leakage stays at least 31 decibels below a tone. The width counts in parts of 500 Hz, half our sample rate. That makes almost 6 Hz, and two tones closer than that melt into one.

6. **Export the window**

   The export needs a name, so I call it w. Export it, and it's in the workspace. Its mean is the coherent gain, the same number as in the app.

7. **Put it into tones.m**

   In our function the window is made as long as the signal, and every sample of the signal is multiplied by its value there. We divide by the sum of the window, and that corrects the height.

8. **The heights are right**

   Run it on the whole log. The motor stands at 0.8 as before. From now on a short piece won't fool us with its leakage.
