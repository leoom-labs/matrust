# Change a block

Give blocks clear names and let them read their values.

[Watch the video](https://matrust.dev/course/2003-block-parameters/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **A number says little**

   The model of the drive runs, but its numbers are typed into the blocks. In a month nobody will know what 0.0522 was.

2. **Load the values of the rover**

   The file rover.mat keeps every value of our rover under a name. After loading, gain and tau stand in the Workspace, the list of all variables.

3. **Name the blocks**

   Double click the name under a block to change it. The gain becomes Volts to speed, and the transfer function is our Rover speed.

4. **Type a name instead of a number**

   Open the gain and write gain into the field. From now on the block looks up the value in the Workspace. In the denominator, tau takes the place of the time constant.

5. **Run it again**

   The curve is the same as before. Half a second after the start, the rover does almost 0.6.

6. **Change one value**

   With thirty kilos on board the motor needs longer, so tau grows to 0.38. Run again, and at the same moment we're below 0.5. The blocks didn't change at all.

7. **Let the model bring its values**

   Without these two names the model wouldn't run. This command tells it to set them itself, every time before it opens.

8. **Try it with an empty Workspace**

   Save and close the model, clear the Workspace, and open it again. The command who lists the variables. Gain and tau are back, so this one file is all that anybody needs.
