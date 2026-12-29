# Pick rows, columns and blocks

Read, change and delete parts of a matrix by row and column.

[Watch the video](https://matrust.dev/course/202-pick-elements/) (1:25)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The plan is a matrix: rows and columns**

   This is the plan for the rover's first test drive. Every row is one moment, with the time on the left and the speed on the right. Two things have to change, so first we need to point at parts of it.

2. **One row: row number, then a colon**

   Round brackets pick from a matrix, row first, then column. Row 2, and a colon for all columns. At 2 seconds the rover should do 0.175 metres per second.

3. **end is always the last row**

   The word "end" stands for the last row, so you don't have to know how many there are. At 36 seconds the rover stands still.

4. **A block: from row 6 to row 9**

   Between 10 and 16 seconds the rover will cross a cable on the floor. Rows 6 to 9 are that part of the drive. The plan says 0.7 there, and that's too fast for a cable.

5. **The same brackets on the left change it**

   Put the brackets on the left of the equals sign, and you write into the matrix. We only want the speed, so this time it's column 2 instead of the colon.

6. **Empty square brackets delete a row**

   We can also stop 2 seconds earlier. Set the last row to a pair of empty square brackets, and it's gone. The Workspace says 18 by 2 now.

7. **Put both changes into plan.m**

   So that the changes stay, I add both lines to the script. The plot now takes its two columns from the matrix, a colon for all rows.

8. **Slower over the cable**

   F5 draws the new plan. There's the dip where the cable is, and the drive ends at 34 seconds.
