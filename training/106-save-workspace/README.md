# Save your variables and get them back

Keep the rover's numbers in a MAT file and load them later.

[Watch the video](https://matrust.dev/course/106-save-workspace/) (1:11)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **What's in the Workspace?**

   The script has filled the Workspace with the rover's numbers. Other parts of the project need them too, so let's put them in a file. First, whos lists what we have. Every line gives a name, its size and its type.

2. **Leave out what you don't need**

   voltage and speed were only for the plot. clear with their names removes these two. 11 variables are left.

3. **Save them in one file**

   Save workspace writes all of them to a MAT file. Version 7 is fine for us. 7.3 is meant for very big data. We call it rover.mat, and there it is under Files.

4. **A test: empty the Workspace**

   Would we really get them back? clear on its own removes everything. Now there's nothing left in memory.

5. **Load the file**

   Double click the file, and you see what's inside. You could tick single names. We take them all, and press Load selected. All 11 are back, with their values.

6. **Give a result its own name**

   At 12 volts, half the battery, the rover drives this fast. The result is called ans, and the next one would replace it. Click it, press F2, type a better name and press Enter. Now half_speed stays until you clear it.
