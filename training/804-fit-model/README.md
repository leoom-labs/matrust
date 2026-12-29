# Fit your own model to data

Write the formula yourself, and see why the first guess matters.

[Watch the video](https://matrust.dev/course/804-fit-model/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The voltage falls in two ways**

   Each dot is one moment of our drive. At first the voltage falls fast, and later it follows a straight line. So we need a formula that can do both.

2. **Choose curve fitting**

   The app Optimize can fit any formula to data. So we choose curve fitting.

3. **Type the formula**

   We begin with a straight line, and add a part that fades away. The solver has to find the four numbers in it.

4. **A first guess and the data**

   It starts from our guess. I take 25 volts, and rough numbers for the rest. Then come the data, first the used charge in amp hours, and then the voltage of the battery.

5. **It looks finished, but it is wrong**

   We press Run and look at the numbers. The exit flag is positive, so all seems well. But the picture shows only a straight line. It misses the fast part at the beginning.

6. **A better guess**

   The last number says how much charge the fast part takes. That's about half an amp hour, not 100. So we correct it and run again.

7. **Now it follows the dots**

   Now the curve follows the dots from the start. The sum of squares fell from 3.15 to 1.29. And one number is useful right away: we lose 0.24 volts with each amp hour.

8. **Keep the model**

   We export the result, and save the four numbers in a file. Next time we can start from here.
