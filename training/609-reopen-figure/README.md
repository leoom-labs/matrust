# Save a figure and reopen it later

Keep a plot that you can still edit weeks later.

[Watch the video](https://matrust.dev/course/609-reopen-figure/) (1:24)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A picture can't be changed any more**

   Our report on the long drive has its picture. But next month somebody will ask for another title, and you can't edit a PDF or a PNG. So we save the figure itself.

2. **Save the figure, not a picture of it**

   Press Save in the figure's toolbar, and it asks for a name and a folder. We call it drive.mrfig. That's the program's own format, and it keeps the data, the axes and all labels.

3. **Close it and clear everything**

   The star behind the name is gone, so the file is up to date. But is it all in there? Let's be strict and close the figure. Then clear removes every variable.

4. **Open it with a double click**

   The Workspace is empty now, and here's our file. A double click, and all three plots are back, without the script and without the log.

5. **It's still a figure, not a photo**

   Properties opens as before. This time we write the date into the title and press Apply changes. The star is back, so save once more.

6. **Use .fig to share it with MATLAB**

   Does a colleague work with MATLAB? The command savefig with the ending .fig writes that format. Keep the mrfig as your own copy, because it leaves nothing out.

7. **Picture for the report, figure for you**

   So save both every time: the PDF for the reader, and the mrfig for the day when somebody wants a change.
