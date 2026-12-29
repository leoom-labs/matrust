# Respect the limits of the motor

Give a controller its limits and see what they cost.

[Watch the video](https://matrust.dev/course/1902-predictive-limits/) (1:30)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The battery has only 24 volts**

   This controller plans ahead, but it doesn't know our battery. For 1.2 metres per second it asks for more than 25 volts. The battery ends at 24.

2. **Copy the controller**

   We keep it for comparison, under the name free. Duplicate makes a copy with all its settings, and the copy gets the name limited. So far, both are the same.

3. **Set the highest voltage**

   A limit that the controller must never cross is called a constraint. The highest voltage goes into Max: 24.

4. **Limit the jump as well**

   A sudden jump of the voltage pulls hard on the gears. A rate limit says how far the voltage may rise in one step. We allow 3 volts. The free controller starts with a jump of 11. Apply hands over both limits to the copy.

5. **Give both the same test**

   Under Compare I choose free, the controller without limits. Then both drive the same scenario.

6. **It plans with the limits**

   Limited climbs in a straight line, 3 volts with every step, and stops at 24. It knows the limit while it plans, so nobody has to cut the voltage later.

7. **What the speed pays**

   The tab Outputs shows what the limits cost. After half a second, free drives 1.15 metres per second and limited not quite 1. At one second, both have arrived.

8. **Keep the limits**

   Both limits go into the file with the model, so nobody has to remember them. Look them up in the data sheet before you tune anything else.
