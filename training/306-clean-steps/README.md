# Chain the cleaning steps

Put cleaning steps in the right order and keep them as a script.

[Watch the video](https://matrust.dev/course/306-clean-steps/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Four steps, one after the other**

   The Data Cleaner works through its list from top to bottom. Here two steps fill the gaps, the third smooths the current, and the fourth should take out its spikes.

2. **But the spikes are still there**

   In the Summary, the highest current is still 13 A. Smoothing has spread every spike over its neighbours, so it doesn't stand out as clearly, and the search misses some.

3. **Spikes go first**

   Select the outlier step and press "Up". It moves in front of the smoothing, and the maximum drops to 3 A. The order matters.

4. **One value every 10 seconds**

   "Retime" comes last, so it goes in after step 4. Choose a custom step, because we give the time between two values ourselves. 10 seconds from one value to the next is enough for a two-hour drive. 3595 rows become 720.

5. **Keep the steps as a script**

   "Generate script" writes one line of code for every step. We call the file clean_drive.m.

6. **Let it load and save by itself**

   Clear the Workspace, so that nothing old can help, and open the script. Two lines at the top load the raw log as a timetable. Two more at the end save the result in drive.mat, column by column.

7. **One word for the whole job**

   Now its name runs everything. There's drive.mat, clean and ready, and the next log won't take longer than this.
