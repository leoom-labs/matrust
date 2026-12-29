# Remove 50 Hz hum

Cut one tone out of a signal and leave the rest alone.

[Watch the video](https://matrust.dev/course/1303-notch/) (1:32)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two strong tones in the shaking signal**

   The rover's shaking sensor picks up two strong tones. At 33 Hz that's the motor, the one we want to watch. The other one, at 50, isn't the rover at all. It's hum from the mains.

2. **Ctrl+K finds the Filter Designer**

   Press Ctrl+K and type "filter". The Filter Designer is the first hit, so a press of Enter opens it.

3. **Choose the response: Notch**

   A lowpass won't help much here, because the hum sits so close to the motor. We need a narrow slot at one frequency. That's called a notch.

4. **Describe the slot with three numbers**

   We make it 4 Hz wide. Much wider, and it would start to touch the motor. It sits at 50 Hz, right on top of the hum, and our sensor takes 1000 samples a second. The curve on the right follows every change.

5. **Read the curve before you use it**

   This curve tells you what gets through. Zero decibels means untouched, and that's where the motor is. At 50 Hz there's a deep hole, and next to nothing comes out.

6. **Apply the filter to the signal**

   Now use it. Type the name of the signal, "shake", and press filtfilt. It runs the filter forwards and then backwards, so nothing shifts in time. The result lands in y.

7. **Draw the tones again**

   Did it work? We draw the same plot again, this time for y, and in a new figure. The hum is gone, and the motor still stands at 0.8, as it did before.

8. **Keep the filter with the project**

   The next drive will hum too. So save b and a, the numbers of the filter, and the notch is now a file in the rover's folder.
