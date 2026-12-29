# Time and actions in a chart

Stop, wait three seconds for the photo, and drive back.

[Watch the video](https://matrust.dev/course/2112-chart-events/) (1:30)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The rover should come home**

   Our rover drives to the plate, and there it stays. But it should only wait three seconds for a photo, and then drive back to the start.

2. **Wait for a time**

   The first new state is called Back, and I put it below Stop. The arrow to it says after three seconds. That's an event, a moment the chart waits for. The clock starts when Stop begins.

3. **Drive backwards**

   When Back begins, its entry action sets the wish to minus 0.5. Minus means backwards, and only half as fast, because the rover can't see what's behind it.

4. **And at home**

   The last state is called Home. There the wish is zero again, because the rover is back. The arrow to it waits until more than 3.9 metres are left to the plate. Ten centimetres before the start is close enough.

5. **The whole trip**

   I press Apply, go back to the model, and run the whole trip once. The scope shows the speed. The rover drives, it waits for three seconds, it drives back and stops.

6. **Where it was**

   Below is the way. It goes up to the plate, stays there for the photo, and comes back, almost to the point where it began.

7. **The rover decides**

   I save the model as rover, because that's what it is now. It began with one motor. Now it drives, waits, comes home and cools its motor, and nobody touches a button.
