# Put several plots in one figure

Stack speed, current and voltage over one shared time axis.

[Watch the video](https://matrust.dev/course/603-panels/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Three curves don't fit in one plot**

   How hard does the long drive work the battery? For that we need speed, current and voltage side by side. In one plot, the voltage takes the top, and the other two are squeezed flat at the bottom.

2. **Divide the figure into three panels**

   So in the script that draws the speed, we keep the data and drop the rest. tiledlayout cuts the figure into three rows and one column.

3. **nexttile opens the next free panel**

   nexttile takes the first panel. From here on, plot, ylabel and grid work as they always do. The title goes on this one, because it's at the top.

4. **Current and voltage get the same line**

   The other two panels repeat that line with another curve. Only the last one gets the time below it, because all three share it.

5. **Tie the time axes together**

   One more line: linkaxes keeps the three time axes the same, whatever you zoom into. That's why each panel got a name.

6. **Read across the panels**

   Press F5. Now look here, shortly after minute 104. The speed is nothing special, but the current jumps to 3 amps, and the voltage drops. That's the rover on a hill.

7. **Zoom one panel, and all follow**

   Hold Ctrl and turn the wheel over one panel. The other two come along, so you always compare the same minutes.

8. **Save the script**

   The first line should say what the script does now. Then Ctrl+S, and the whole drive is one key press away.
