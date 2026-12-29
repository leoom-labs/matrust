# Build a small app in code

Write a range calculator with a window, a button and a plot.

[Watch the video](https://matrust.dev/course/2207-app-code/) (1:29)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **How far will the battery still take us?**

   The long drive used a quarter of the battery. Our function range_left says how far the rest will go, but it wants four variables in the right order. A small window is easier, and this time I write it in code.

2. **A window with a grid**

   uifigure opens a window, and uigridlayout divides it into two rows and two columns. The top row gets 40 pixels, and the plot gets the rest.

3. **Three parts and their handles**

   A button, a label and axes go into the grid, and the axes fill the second row. The names on the left are handles. With them, the code can change these parts later.

4. **Say what the button does**

   The at sign makes a small function that runs later, when the button is pressed. It passes on the axes and the label, because those two will change.

5. **Load a drive and calculate**

   calculate first asks for a file, as in the dashboard. range_left gives the kilometres, and through its handle, the label shows them with one decimal.

6. **Draw the energy that's left**

   These lines work out the distance and the energy that's left. The solid line shows how the energy went down, and the dashed one goes on to zero.

7. **Run it and load the long drive**

   I save and run it, and the window opens with an empty plot. The button asks for a file, I choose the long drive, and calculate does the rest.

8. **The answer for the long drive**

   And there's the answer. The label says 13.2 kilometres. The dashed line ends near 17.7, because we've already driven 4.5.
