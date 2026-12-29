# Import a messy CSV file

Turn a raw log into a table with names, dates and numbers.

[Watch the video](https://matrust.dev/course/301-import-file/) (1:15)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The log of a two-hour drive**

   The rover has been on a long drive, and its logger wrote a line every two seconds. All of it is in this one file. Double click it, and the Import Tool opens.

2. **Check where the data starts**

   Loggers often put some text at the top. The names of the columns are in line 3 here, and the readings start in line 4. Both were found by themselves, but I always check these two.

3. **Every column gets a type**

   The first column became a date and time, the others are double, ordinary numbers. That's what we want.

4. **The preview shows 200 rows**

   These are only the first 200 rows, and they look fine. Further down, the wheel sensor dropped out. So let's start at line 250 for a moment.

5. **Empty cells become NaN**

   The shaded cells are empty in the file. They turn into NaN, "not a number". That way, nobody takes them for a standstill.

6. **Import all rows as a table**

   Clear the field again, and all 3600 rows are back. The table gets a short name, "drive", because we'll type it often. Now press Import.

7. **Draw a column by its name**

   Our table waits in the Workspace. Type its name, a dot and the column. There's the whole morning, with every stop. Even the clock times on the axis come from the file.
