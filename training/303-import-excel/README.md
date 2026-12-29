# Import one sheet of a workbook

Read one sheet of an Excel file and keep the import as a script.

[Watch the video](https://matrust.dev/course/303-import-excel/) (1:12)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Three days in one workbook**

   The rover drove on three days in April, and all the readings ended up in one Excel workbook. We only need the second day. Double click the workbook, and it opens in the Import Tool.

2. **Choose the sheet**

   Every day has its own sheet, and the first one is shown. We pick day2. Check the dates in the preview. The 8th of April, that's right.

3. **Choose the rows**

   Row 1 holds the names, so the data starts in row 2. We stop at row 36, because then the rover took a break.

4. **Timetable: every row has its time**

   As output we take a timetable. The time is no longer a column then, it labels the rows. That helps later, for example with averages per minute.

5. **Keep the import as a script**

   We could press Import now. But more days will follow, so generate a script instead. It wants a name and a folder. We call it import_day.m.

6. **One word imports the day**

   Its name in the Command Window now does the whole import. There's our timetable, with 35 rows.

7. **Change one word for the next day**

   Double click the script in the Files panel, and it opens in the Editor. Here's the name of the sheet. For the third day, change this one word and run the script again.
