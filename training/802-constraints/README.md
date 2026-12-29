# Keep the solution inside limits

The best speed for the battery is too slow for the team.

[Watch the video](https://matrust.dev/course/802-constraints/) (1:23)

## Files

Copy the files from [start](start/) to a folder of your own to follow along. [finish](finish/) shows what you have at the end.

## Steps

1. **The cheapest speed is too slow**

   0.70 metres per second needs the least energy. But then everybody has to wait for the rover. Our team wants at least 0.8.

2. **Bounds set the lowest and highest speed**

   So we tick Bounds and scroll down to the new fields. The lower bound is 0.8, and the upper bound is 1.25, because the motor can do no more.

3. **The solver stops at the limit**

   We run it again, and the solver has to stay inside. Now the answer is 0.80 metres per second, and a metre costs 40.2 joules. That's less than one percent more.

4. **The valley lies outside the limits**

   The map shows why it stops there. To the left it still goes down, but here's the limit.

5. **A rule can also be a formula**

   There's a second rule. Our round is 500 metres long, and it may take ten minutes at most. So we write the time minus 600 seconds, and that mustn't go above zero.

6. **Now the time decides**

   The second rule is stricter. The best speed is now 0.83, for 40.4 joules a metre. And the violation is almost zero, so the rover keeps both rules.

7. **The script knows both rules**

   At the end we generate the script again, under the same name. The old file gets replaced, and that's what we want. Here are the two bounds for the speed, and here's the rule for the time.
