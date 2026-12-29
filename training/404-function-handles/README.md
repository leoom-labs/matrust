# Pass a function to a function

Write a loop once and hand it the calculation you need.

[Watch the video](https://matrust.dev/course/404-function-handles/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **One loop, many questions**

   Here are two test drives in one variable, with a column of speeds each. What's the mean? How fast did we get? Every question needs the same loop, and only the calculation is different.

2. **The second input is a function**

   So we write that loop once, in a function called summarize. The first input is our list of drives. The second one, f, is a calculation that somebody hands over.

3. **f works like any other function**

   Each drive gets one place in the answer. In the loop, f receives the speeds of drive k. What f does with them is none of our business here.

4. **An @ hands over the function**

   Saved as summarize.m, it can answer the first question. The at sign means: don't calculate a mean now, pass the function on. The two drives had 0.58 and 0.62 metres per second.

5. **Another question, the same loop**

   Swap mean for max and leave the rest as it is. The loop runs again, now with the other function. These are the top speeds.

6. **Write your own with @(x)**

   How often did we drive fast? No ready function knows that, so we write one on the spot. x stands for the speeds. The comparison gives ones and zeros, and their mean is the share.

7. **A new question costs one line**

   On the short trip about 6 percent of the readings were above 0.8 metres per second. On the long drive it was 35. We never touched the loop again.
