# Keep mixed data together

Put names, long columns and notes into one struct array.

[Watch the video](https://matrust.dev/course/403-structs-cells/) (1:16)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two test drives of different length**

   We have two test drives by now. The short trip is a table with 36 rows, and the long drive has 720 readings. A matrix can't hold both, because its columns must be equally long.

2. **A struct keeps values under names**

   A struct can. It keeps values under names, so the first drive gets a name of its own, and next to it the column with its speeds.

3. **The next number is the next drive**

   With a 2 in the brackets we describe the second drive, under the same names as before. Its column is twenty times as long, and that's fine here.

4. **Curly brackets collect the notes**

   Then there are my notes, one for the first drive and two for the second. Curly brackets make a cell array, and every cell keeps its own text, short or long.

5. **Curly brackets also open a cell**

   This is the first note of drive two. Mind the brackets: curly ones give you the text. With round ones you'd get a cell that holds the text, and that's a common trap.

6. **One loop goes through all drives**

   Now one loop is enough for everything. It takes one drive after the other, and prints the name with the mean speed.

7. **One variable, one file**

   All we know about the drives sits in one variable. We save it as drives.mat, and the next test drive becomes number three.
