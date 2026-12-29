# Find a function and read its help

Half a name, Tab and help lead you to the right function.

[Watch the video](https://matrust.dev/course/104-find-help/) (1:15)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A question for our curve**

   Our script draws the speed for every voltage. But which voltage gives us 1 metre per second? We could read it off the curve. A function gives us the exact number.

2. **Ctrl+K searches everything**

   Ctrl+K searches actions, settings and functions. A value between two known points is found by interpolation, so I type the first letters of that word. Here are the functions that start like this.

3. **Half a name, then Tab**

   The prompt can do the same. Type the first letters there. Press Tab, and the same names appear. I'll take interp1, for data with one input.

4. **Read the help**

   Put the word help in front of it. The first line says what it does, the next ones how to call it. x and v are the points we know, xq is the place we ask about.

5. **Try the example first**

   There's an example too. Select it and press Ctrl+C. Paste it at the prompt with Ctrl+V. 2.5 is halfway between 2 and 3, and 25 is halfway between 20 and 30. That makes sense.

6. **Now with the rover's numbers**

   For the rover, the known points are speed and voltage, and we ask about 1. We need 19.2 volts for 1 metre per second. Half a name, help, example: this works for every function that's new to you.
