# Work with a table

Read a log, add a column, sort it and average by group.

[Watch the video](https://matrust.dev/course/205-tables/) (1:14)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Read the log into a table**

   The rover has done its first test drive, and we kept a short log of it. readtable reads the file and takes the names of the columns from its first line. The head of the table shows time, ground, speed, voltage and current.

2. **A dot and a name pick a column**

   Write the table, a dot and the name, and you have that column. You never have to know that speed is number three. The average speed was 0.58 metres per second.

3. **A new name makes a new column**

   What did the drive cost the battery? Power is voltage times current, line by line, so there's a dot before the star. The name "power" is new, and the table gets a sixth column.

4. **Sort the table by power**

   sortrows puts the hungriest moments first, and every line stays together. The top one took 38 watts from the battery, and there's no concrete among the first five.

5. **One average for every kind of ground**

   Does the ground make such a difference? groupsummary makes one group for every kind of ground and takes the mean power of each. Concrete needs 25 watts, and gravel 30.

6. **Save the table with its new column**

   writetable saves it all as trip.csv, under a new name, so the first log stays as it was. The file lies in the project folder, and now it knows the power too.
