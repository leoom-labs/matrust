# Shape the pulses and read the eye

Make the radio signal narrow with a root raised cosine filter.

[Watch the video](https://matrust.dev/course/1505-pulse-shape/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The pulses are still square**

   The rover's radio must stay in its own channel. But the pulses in waveform.mat have no shape yet. Each symbol holds its value for 4 samples and then jumps to the next one.

2. **Square pulses are wide**

   That's why these side lobes reach so far to both sides.

3. **Root raised cosine rounds them**

   Under the samples we pick Root raised cosine. Rolloff says how soft the edge of the spectrum gets, and 0.25 is a common choice.

4. **The side lobes are gone**

   We generate it again, and now everything stays between these two edges. The neighbours have their channels for themselves.

5. **Read the eye**

   Eye cuts the signal into short pieces and lays them over each other. In the middle it should reach four levels, but the lines are still spread out.

6. **The receiver has the other half**

   Root means only half of the filter is in the sender, and the receiver has the other half. Raised cosine is both halves together, so we generate that one too.

7. **Now the eye is open**

   The lines meet at four levels now, and the gaps between them are wide open. That's where the receiver reads each symbol.

8. **Send the first half**

   The rover sends the first half, so we go back to Root raised cosine and generate the signal again. Export brings it to the Workspace, and now waveform.mat has the shaped signal. It replaces the old one.
