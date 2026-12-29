# Choose columns and their types

Import what you need, in the right type, without the bad rows.

[Watch the video](https://matrust.dev/course/302-import-columns/) (1:26)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Leave out what you can't calculate with**

   The log of the long drive is open in the Import Tool, all eight columns of it. We want numbers. status is only text, so take its tick away. It turns grey and won't be imported.

2. **Set the type and the date format**

   Every column has a type, and this one is a date and time. But 12.05, is that the 12th of May or the 5th of December? Write the format down, day first, and nobody has to guess.

3. **Find the rows the logger lost**

   Right before 8:26 the logger restarted, and it wrote ERR for every sensor. "Omit the row" throws such rows away. A red number marks each one.

4. **Check how much you lose**

   Now clear the start line again, and look at the size. 140 rows would be gone, and only five of them were restarts. The others miss a single sensor, and we can still repair those. So let's go back to "Fill with missing".

5. **Import, then drop five rows**

   We import it as "drive", and it waits in the Workspace. Then we remove only the rows without a voltage, because that sensor never failed alone. 3595 rows are left.

6. **Turn the clock into seconds**

   For the file we want plain numbers. So the clock time becomes seconds since the start.

7. **Save plain columns**

   As a struct, the table can be saved column by column. That takes two short lines. There's drive-raw.mat, with seven columns, gaps included.
