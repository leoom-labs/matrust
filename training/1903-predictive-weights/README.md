# Trade speed for calm

Change one weight and compare a fast with a gentle controller.

[Watch the video](https://matrust.dev/course/1903-predictive-weights/) (1:28)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **It keeps the limits, but it hurries**

   This controller stays below 24 volts, but it climbs as steeply as we allow. The camera on the rover would shake at every start.

2. **Copy the controller**

   Duplicate makes a copy with the same model and the same limits, and we call it calm. We'll change one number in it, so every difference in the curve comes from there.

3. **What a weight does**

   The controller gives every plan penalty points and takes the plan with the fewest. A weight is the price of one mistake. This one is for a wrong speed, this one for a change of the voltage.

4. **Make every change more expensive**

   I raise the price for a change from 0.1 to 0.5. The limits stay as they are. Apply hands the new price to calm, and limited keeps the old one.

5. **Compare it with the fast one**

   We compare with limited, the fast one from before, and give both two seconds this time, because the calm one will need longer.

6. **A softer start**

   The voltage now rises in a soft curve. It never needs the full 3 volts per step, and it never touches the 24.

7. **The price is time**

   The tab Outputs shows what the calm start costs. Limited passes 1 metre per second after half a second. Calm needs about a third of a second more. For pictures I'd take calm.

8. **Keep the weight**

   The new weight goes into the file with the limits. Change one weight at a time, then you know what did it.
