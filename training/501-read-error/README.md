# Go from the message to the line

Read an error message, jump to the line and fix it.

[Watch the video](https://matrust.dev/course/501-read-error/) (1:12)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **How far would the battery still last?**

   After the long drive, I'd like to know how far the rover still gets with this battery. A colleague left us a function for it: it takes the columns of the log and gives back kilometres.

2. **Load the log and call it**

   So load the clean log with its seven columns, and call range_left with four of them.

3. **The message says where and why**

   It stops with an error. First comes the place: range_left, line 4. Then the reason: 720 by 1 times 720 by 1 can't be multiplied.

4. **Jump to the line**

   The Editor has a button for that, "Go to error". It marks line 4, where voltage is multiplied by current.

5. **One dot is missing**

   The star alone multiplies matrices. We want each voltage times its own current, so the star needs a dot in front. Save the file.

6. **It runs, but is it right?**

   Go back to the Command Window and call it again. No error now, but 1055 km?

7. **Compare it with what you know**

   Add up the speeds, times 10 seconds for each reading. The whole drive was about 4 km, and it took a quarter of the battery. So 1055 km can't be right, and no message will ever tell you that.
