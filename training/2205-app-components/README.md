# Use lists, switches and tabs

Let people choose what the app shows, on two pages.

[Watch the video](https://matrust.dev/course/2205-app-components/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One window for several questions**

   So far, the dashboard only shows the speed. The drive also holds the current and the temperature, and the shaking from the test bench belongs here too.

2. **A list of choices**

   A Drop Down shows one choice and opens the others with a click. It goes into the free cell and gets a clear name. The items are the words people read. Value is the one they picked, and at the start that's Speed.

3. **A switch for a closer look**

   A switch knows two positions. I've put one in the next cell, for the whole drive or for ten minutes of it.

4. **Both call the same function**

   Each of them gets a callback, with one single line: draw again.

5. **Teach the function the new choices**

   The name from the list picks the column of the drive, and its unit is ready below. If the switch says ten minutes, xlim shows five before the slider and five after it.

6. **Pages for different things**

   The shaking gets a place of its own. Tabs are pages in one window, and these lines in the startup function make two of them. The second page draws the tones, before and after the filters.

7. **Ask the dashboard**

   Time to try it out, so I save the app and run it. I open the list and choose the current, then I pull the slider to minute 105, to the hill. Switched to ten minutes, the hill stands out with almost 3 amperes.

8. **The shaking has its own page**

   On the other page, the motor's tone at 33 hertz stays, and the tones at 50 and 180 are gone.
