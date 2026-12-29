# Stop the code where it goes wrong

Set a breakpoint and look at the values while the code waits.

[Watch the video](https://matrust.dev/course/502-breakpoint/) (1:07)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **1055 km can't be right**

   Our function says that the rover still gets 1055 km far, with a battery that was a quarter empty after 4 km. There's no error message, so we have to look inside while it runs.

2. **Code and commands in one window**

   Open the function. In the Editor's menu, "Dock back" puts it into the main window, above the Command Window.

3. **Click beside the line number**

   The energy comes first, in line 6. Click next to number 7. The red dot is a breakpoint, and the code will stop there, before this line runs.

4. **Call the function as always**

   Start it as before, with the same four columns. The green arrow shows the line where it waits.

5. **The prompt has changed**

   K>> means that we're inside the function now. The Workspace shows its own variables, not ours.

6. **Ask for the values**

   Type a name to see its value. The drive used 1 Wh? Now the mean power: 30 W. In two hours that makes 60 Wh, so the energy is 60 times too small.

7. **End the debugging**

   So the fault sits in energy_used. "Quit Debugging" ends the run, and another click takes the red dot away.
