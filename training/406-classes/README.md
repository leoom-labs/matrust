# Write a small class

Keep a value and the code that changes it in one place.

[Watch the video](https://matrust.dev/course/406-classes/) (1:22)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A charge that every drive changes**

   Every drive takes some charge out of the rover's battery. We have the current of the long drive, and we'd like to know what is left. Let's give the battery a small class of its own.

2. **Properties: what a battery knows**

   "classdef" and a name begin the class. Under properties stands what every battery knows. Ours knows its charge, and a full one has 10 amp hours.

3. **Methods: what a battery can do**

   Methods are the functions that belong to it. Ours is called use. It gets the battery, a current and the seconds between two readings, and takes that charge away.

4. **The class name makes a battery**

   Save it as Battery.m, the name of the class. Battery makes a new one, and it's full.

5. **Why is it still full?**

   Now send it on the long drive, and then ask for its charge again. Still 10. This is a value class, so "use" has changed a copy, and we threw the copy away.

6. **A value class: keep the answer**

   So let's put the answer back into b. Now 7.6 amp hours are left.

7. **A handle class changes itself**

   The other way is one word in the first line, handle. Every method then works on the battery itself. The same call as before, and this time the charge has gone down.

8. **Which one should you take?**

   A handle suits a thing that exists once, like this battery. For plain numbers and results I'd stay with a value class, because nothing changes behind your back.
