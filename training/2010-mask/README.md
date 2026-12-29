# Give a subsystem its own dialog

Turn the load of the rover into a field that anybody can fill in.

[Watch the video](https://matrust.dev/course/2010-mask/) (1:21)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **What happens with a load?**

   The rover will carry up to thirty kilos. To try that, nobody should have to search inside the motor for the right number.

2. **Create a mask**

   In the parameters of the Motor, open Edit mask. A mask is a dialog of your own that sits in front of the subsystem.

3. **Describe the fields**

   Three variables: the load, the gain and the time constant. The number behind each name is its place in the dialog. Each one gets a starting value, with a bar between them. The last line holds the texts for the dialog.

4. **Use the load inside**

   Look under mask opens the subsystem behind the dialog. Every kilo makes the motor slower by one part in 32, so the time constant grows with the load.

5. **Fill in the dialog**

   Now a double click on Motor opens our own fields, and nothing else. I set thirty kilos, the most this rover will carry.

6. **See the difference**

   I run it and open the scope. At the top, the curve isn't as flat as before. Closer up, the speed climbs to 1.07, seven percent too high. The gains were found for an empty rover.

7. **Leave it empty again**

   The empty rover stays our normal case. Back to zero and save. The numbers live in the block now, so the model needs nothing from the Workspace.
