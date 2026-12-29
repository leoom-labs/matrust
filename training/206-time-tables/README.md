# Turn readings into minute values

Calculate with clock times and average a log minute by minute.

[Watch the video](https://matrust.dev/course/206-time-tables/) (1:10)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Every reading has a date and a time**

   How did the battery hold up on the first test drive? Read the log and look at its first rows. The log has a date and a time in every line, about every 20 seconds. readtable knows what that is and makes it a datetime.

2. **Take two times apart**

   With a datetime you can calculate. Take the last time minus the first, and the drive took 11 minutes and 35 seconds.

3. **A timetable knows when each row happened**

   table2timetable puts the time in front of every row. From now on it's the label of the row.

4. **retime makes one row per minute**

   Take voltage and current, because you can't average the word "gravel". Then say "minutely" and "mean". Out come 12 rows, one for every minute, whether it had two readings or four.

5. **The time goes straight into a plot**

   First draw every reading as a dot. The time is a column like any other, so it can go along the bottom. Then keep the picture with "hold on", and draw the minute values on top as a line. The axis shows the time of day.

6. **What the battery did**

   Single readings jump up and down by a few hundredths of a volt. The line shows where it's going: from 25.7 volts down to 25.3 in twelve minutes.
