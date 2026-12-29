# Filter values with a condition

Find, count and use the values that answer a yes or no question.

[Watch the video](https://matrust.dev/course/203-filter-values/) (1:12)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **How long does the rover stand still?**

   The plan for the first test drive has a time in every row, and next to it a speed. For how much of that time does the rover stand still? You could count the zeros here. In a log with thousands of rows you can't.

2. **Ask the whole column one question**

   So ask the speed column: are you equal to 0? Two equals signs compare. A single one would store a value. Every row gets its own answer, 1 for yes and 0 for no.

3. **sum counts, mean gives the share**

   Add the answers up, and you know how often it was yes. Six moments. The mean of ones and zeros is a share. The rover stands for a third of the time.

4. **Use the answer in place of a row number**

   When does it stand? Put the answer where a row number would go, and you get only those rows. At the start, and from 26 seconds on, in front of the plate.

5. **The tilde turns the question around**

   The tilde means "not", so this takes the rows where the rover moves. While it moves, it does 0.46 metres per second on average. The zeros don't pull that number down any more.

6. **Mark these moments in the plot**

   The same answer also picks points for a plot. We put a red ring on every moment where the rover stands. All six are where they should be, at speed 0.
