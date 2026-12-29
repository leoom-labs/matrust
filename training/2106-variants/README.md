# Keep two versions in one model

Try a better controller without throwing the old one away.

[Watch the video](https://matrust.dev/course/2106-variants/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A controller that doesn't know the limit**

   At the start, our rover still gets 13 percent too fast. The battery stops at 24 volts, but the controller doesn't know that. It keeps adding up the error, and later it has too much.

2. **A place for several versions**

   Where the controller was, there's now a Variant Subsystem named Versions. A variant is one of several versions for the same place, and a run uses only one of them.

3. **A copy of the old one**

   Inside, there's the old controller, named plain, and it stays as it is. I copy it, put the copy below it and call it limited. From now on I only change the copy.

4. **The copy learns the limit**

   In its dialog, I go down to the limits and tick Limit output. Then I enter 24 volts as the upper limit, and minus 24 as the lower one. With clamping, it stops adding up the error while the voltage is at the limit.

5. **Choose the version**

   First comes a run with the plain one, so I can compare. Then I click Versions with the right mouse button, open its parameters, and choose limited.

6. **Both runs in one picture**

   The dashed curve is the old controller, with its 13 percent. The new one goes to one metre per second and stays there.

7. **The old one stays**

   I save the model with both. If the new controller ever makes trouble, one choice brings the old one back.
