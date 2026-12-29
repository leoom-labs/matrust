# Compare two versions of a script

Find every changed line and see which one matters.

[Watch the video](https://matrust.dev/course/408-compare-files/) (1:21)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **Two versions, two answers**

   We have two versions of the range calculator, and they don't agree. The old one promises 25.7 kilometres with a full battery, the new one 21.7. Which line is behind that?

2. **Ctrl+K finds the Comparison Tool**

   Reading both files line by line takes too long. Press Ctrl+K and type "compar". The Comparison Tool does the reading for us.

3. **Old file left, new file right**

   The old version goes on the left, the new one on the right. Then press Compare. With the older file always on the left, you read the changes in the order they were made.

4. **Coloured lines are different**

   Now the two files stand side by side. Lines with a colour are different, all others are equal. On the right you see how many there are.

5. **Next change jumps to the next difference**

   You don't have to scroll. Next change goes to the first one, and here only the name is new. The second is "parfor" for "for". That changes the time it takes, but not the result.

6. **Leave out what is only spacing**

   In this line somebody added a space, nothing more. Tick Ignore whitespace, press Compare again, and the line is no longer marked.

7. **The line that matters**

   What's left is the formula. The old version counts 8 watts for the computer. The new one has 12, because it includes the lamp. That's where the four kilometres went.
