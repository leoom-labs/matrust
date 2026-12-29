# Put your code into a function

Write a formula once and use it wherever you need it.

[Watch the video](https://matrust.dev/course/401-functions/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The motor speed tells us how fast we drive**

   Motor speed, divided by the gear, times the wheel radius: that's how fast our rover drives. All its numbers are here in the Workspace. I don't want to repeat that formula in ten places, so let's turn it into a function.

2. **The first line names the parts**

   The word "function" starts it. On the left stands the result, v. Then comes the name, and in brackets the three inputs it needs.

3. **The comment below becomes the help**

   The comment under it is more than a note. We'll read it again in a minute, so I add the units. Then the formula itself, and "end".

4. **File and function share one name**

   Save it with Ctrl+S. The file must have the name of the function, or the call won't find it.

5. **Call it with the rover's numbers**

   Now try it at full battery. The motor speed is the battery voltage divided by K, the motor constant. Gear and radius follow in the same order as in the first line. We get 1.25 metres per second.

6. **Its variables stay inside**

   Look for v in the Workspace. It isn't there, because a function keeps its variables to itself. Only the result comes out, and without a name it lands in ans.

7. **One call, three speeds**

   You can also hand over three motor speeds in one go. Three speeds come back.

8. **Your own help page**

   In half a year I'll have forgotten the order of the inputs. Then I ask for help, and there's our comment, units included.
