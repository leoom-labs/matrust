# Save a model for others

One model in two formats, and a check that both give the same.

[Watch the video](https://matrust.dev/course/2114-save-exchange/) (1:19)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A colleague wants the drive**

   The drive model of our rover is finished, and a colleague wants to use it. But they work with another program, and that can't read our own format, mrsim.

2. **Keep the numbers first**

   Before I save anything, I run the model by command and keep the result as a. That's the original, and I'll compare with it later.

3. **Save it a second time**

   Back in the diagram, I choose Save As, and it asks me for a name. The ending decides the format, so I type slx, the format that Simulink uses.

4. **Close it and open it again**

   Never send a file that you haven't opened yourself. So I close the model, and open the new file instead. Both have the same name, and only the ending tells them apart.

5. **Is everything there?**

   Blocks, lines and names are in their places. The motor still has its three numbers: the load, the speed per volt and the time constant. And both controllers came along, with limited as the chosen one.

6. **The same numbers**

   A look isn't enough, so I run this file too, and keep its result as b. Then I subtract one speed from the other. The largest difference is zero, so both files say the same.

7. **Which one to keep**

   Go on working in your own format, and save the other one fresh whenever somebody needs it. Then there's only one original.
