# Thread, ThreadGroup, Mutex, ConditionVariable, Queue and SizedQueue for the
# MRI 1.8 / 1.9 dialects, over mruby-task. A Thread runs as a Task: threads
# preempt each other at task timeslices. The main program is not a task; when
# it blocks (join, value, sleep, Thread.pass, a contended Mutex, an empty
# Queue) it runs the task scheduler until it can continue, and the host gives
# tasks a turn at its own points (RGSS: every frame).
$LOADED_FEATURES << "thread" unless $LOADED_FEATURES.include?("thread")

class ThreadError < StandardError; end unless defined?(ThreadError)

class ThreadGroup
  attr_reader :list_ref
  def initialize
    @threads = []
  end
  def add(thread)
    thread.group.__remove(thread) if thread.group
    @threads << thread
    thread.__group = self
    self
  end
  def list
    @threads.select { |t| t.alive? }
  end
  def __remove(thread)
    @threads.delete(thread)
  end
  def enclose; self; end
  def enclosed?; false; end
end
ThreadGroup.const_set(:Default, ThreadGroup.new)

class Thread
  # The exception a killed thread unwinds with (not reported by join).
  class Kill < Exception; end

  @abort_on_exception = false
  @critical = false
  class << self
    attr_accessor :abort_on_exception, :critical
  end

  def self.__registry
    @__registry ||= {}
  end

  def self.main
    @__main ||= begin
      t = allocate
      t.__init_main
      t
    end
  end

  def self.current
    task = Task.current
    __registry[task] || main
  end

  def self.new(*args, &blk)
    Kernel.raise ThreadError, "must be called with a block" unless blk
    t = allocate
    t.send(:initialize, *args, &blk)
    Kernel.raise ThreadError, "uninitialized thread - check #{t.class}#initialize" unless t.__started?
    t
  end
  def self.start(*args, &blk)
    Kernel.raise ThreadError, "must be called with a block" unless blk
    t = allocate
    t.__start(args, blk)
    t
  end
  class << self
    alias fork start
  end

  def self.list
    [main] + __registry.values.select { |t| t.alive? }
  end

  def self.pass
    if current.equal?(main)
      Task.__root_step
    else
      Task.pass
    end
    nil
  end

  def self.stop
    current.__stop
    nil
  end

  def self.exit
    current.kill
  end
  class << self
    alias kill exit
  end

  # The scheduler's clock in seconds (ticks of 4 ms): it follows the host's
  # time where the host drives it, else the work done, so it always moves.
  def self.__now
    Task.tick * 0.004
  end

  def self.__alive_any?
    __registry.values.any? { |t| t.alive? }
  end

  # Run the scheduler (main program) or yield the CPU (a thread) until the
  # block is true; false when `deadline` passes first.
  def self.__wait_until(deadline = nil)
    loop do
      return true if yield
      return false if deadline && __now >= deadline
      if current.equal?(main)
        next if Task.__root_step
        left = deadline ? ((deadline - __now) * 1_000_000).to_i : nil
        next if Task.__idle_wait(left && left < 0 ? 0 : left)
        return false if deadline
        Kernel.raise ThreadError, "No live threads left. Deadlock?"
      else
        # one tick asleep: waiting threads leave the CPU and the clock to others
        __cr_task_sleep(0.004)
      end
    end
  end

  def initialize(*args, &blk)
    Kernel.raise ThreadError, "must be called with a block" unless blk
    __start(args, blk)
  end

  def __start(args, blk)
    @locals = {}
    @value = nil
    @exception = nil
    @finished = false
    @killed = false
    @priority = 0
    @abort_on_exception = false
    @woken = false
    me = self
    @task = Task.new { me.__body(args, blk) }
    Thread.__registry[@task] = self
    ThreadGroup::Default.add(self)
  end

  def __started?
    !@task.nil? || @main
  end

  def __init_main
    @locals = {}
    @main = true
    @priority = 0
    @woken = false
    @abort_on_exception = false
    ThreadGroup::Default.add(self)
  end

  def __body(args, blk)
    begin
      # yield, not Proc#call: a native frame would keep the task from being
      # preempted at its timeslice
      @value = __invoke(*args, &blk)
    rescue Thread::Kill
      @killed = true
    rescue Exception => e
      @exception = e
      if @abort_on_exception || Thread.abort_on_exception
        Thread.main.__pending = e
      end
    ensure
      @finished = true
    end
  end

  def __invoke(*args)
    yield(*args)
  end

  attr_accessor :__pending, :__group

  def group
    @__group
  end

  def __check_pending
    if (e = @__pending)
      @__pending = nil
      Kernel.raise e
    end
  end

  def __stop
    @woken = false
    if @main
      Thread.__wait_until { @woken }
    else
      Thread.__wait_until { @woken || @killed }
    end
  end

  def join(limit = nil)
    return self if @main
    deadline = limit && Thread.__now + limit
    done = Thread.__wait_until(deadline) { @finished }
    Thread.main.__check_pending if Thread.current.equal?(Thread.main)
    return nil unless done
    Kernel.raise @exception if @exception
    self
  end

  def value
    join
    @value
  end

  def alive?
    @main ? true : !@finished
  end

  def stop?
    !alive? || status == "sleep"
  end

  def status
    return "run" if @main
    return (@exception ? nil : false) if @finished
    st = @task.status
    st == :waiting || st == :suspended ? "sleep" : "run"
  end

  def kill
    if @main
      Kernel.exit
    elsif !@finished
      if Thread.current.equal?(self)
        Kernel.raise Thread::Kill
      else
        @task.terminate
        @killed = true
        @finished = true
      end
    end
    self
  end
  alias terminate kill
  alias exit kill

  def wakeup
    Kernel.raise ThreadError, "killed thread" if @finished
    @woken = true
    self
  end

  def run
    wakeup
    Thread.pass
    self
  end

  def raise(*args)
    exc = case args[0]
          when nil then RuntimeError.new("unhandled exception")
          when String then RuntimeError.new(args[0])
          when Class then args[0].new(*args[1..-1])
          else args[0]
          end
    if Thread.current.equal?(self)
      Kernel.raise exc
    else
      # Delivered when the thread next blocks or passes (the main program at its
      # next join); a running thread is not interrupted mid-instruction.
      @__pending = exc
    end
    nil
  end

  def [](key)
    @locals[key.to_sym]
  end
  def []=(key, value)
    @locals[key.to_sym] = value
  end
  def key?(key)
    @locals.key?(key.to_sym)
  end
  def keys
    @locals.keys
  end

  attr_reader :priority
  def priority=(p)
    @priority = p.to_i
  end
  attr_accessor :abort_on_exception
  def safe_level; 0; end

  def inspect
    "#<#{self.class}:0x#{object_id.to_s(16)} #{status || 'dead'}>"
  end
  alias to_s inspect
end

class Mutex
  def initialize
    @owner = nil
  end

  def lock
    me = Thread.current
    raise ThreadError, "deadlock; recursive locking" if @owner.equal?(me)
    Thread.__wait_until { @owner.nil? } unless @owner.nil?
    @owner = me
    self
  end

  def try_lock
    return false unless @owner.nil?
    @owner = Thread.current
    true
  end

  def locked?
    !@owner.nil?
  end

  def owned?
    @owner.equal?(Thread.current)
  end

  def unlock
    raise ThreadError, "Attempt to unlock a mutex which is not locked" if @owner.nil?
    raise ThreadError, "Attempt to unlock a mutex which is locked by another thread" unless @owner.equal?(Thread.current)
    @owner = nil
    self
  end

  def synchronize
    lock
    begin
      yield
    ensure
      unlock
    end
  end

  def sleep(timeout = nil)
    unlock
    begin
      timeout ? Kernel.sleep(timeout) : Kernel.sleep
    ensure
      lock
    end
  end
end

class ConditionVariable
  def initialize
    @waiters = []
  end

  def wait(mutex, timeout = nil)
    token = [false]
    @waiters << token
    mutex.unlock
    deadline = timeout && Thread.__now + timeout
    begin
      Thread.__wait_until(deadline) { token[0] }
    ensure
      @waiters.delete(token)
      mutex.lock
    end
    self
  end

  def signal
    t = @waiters.shift
    t[0] = true if t
    self
  end

  def broadcast
    @waiters.each { |t| t[0] = true }
    @waiters.clear
    self
  end
end

class Queue
  def initialize
    @items = []
    @waiting = 0
  end

  def push(obj)
    @items.push(obj)
    self
  end
  alias << push
  alias enq push

  def pop(non_block = false)
    if @items.empty?
      raise ThreadError, "queue empty" if non_block
      @waiting += 1
      begin
        Thread.__wait_until { !@items.empty? }
      ensure
        @waiting -= 1
      end
    end
    @items.shift
  end
  alias shift pop
  alias deq pop

  def empty?
    @items.empty?
  end
  def size
    @items.size
  end
  alias length size
  def clear
    @items.clear
    self
  end
  def num_waiting
    @waiting
  end
end

class SizedQueue < Queue
  attr_reader :max

  def initialize(max)
    raise ArgumentError, "queue size must be positive" unless max.to_i > 0
    super()
    @max = max.to_i
  end

  def max=(m)
    @max = m.to_i
  end

  def push(obj, non_block = false)
    if @items.size >= @max
      raise ThreadError, "queue full" if non_block
      @waiting += 1
      begin
        Thread.__wait_until { @items.size < @max }
      ensure
        @waiting -= 1
      end
    end
    super(obj)
  end
  alias << push
  alias enq push
end

module Kernel
  alias __cr_task_sleep sleep
  private :__cr_task_sleep
  # The main program's sleep lets threads run for that long.
  def sleep(*a)
    if Thread.__alive_any? && Thread.current.equal?(Thread.main)
      start = Thread.__now
      if a.empty?
        Thread.main.__stop
      else
        Thread.__wait_until(start + a[0]) { false }
      end
      (Thread.__now - start).round
    else
      __cr_task_sleep(*a)
    end
  end
  private :sleep
end

# ObjectSpace finalizers: run for objects found gone after a collection
# (ObjectSpace.garbage_collect / GC.start through it) and for the rest at exit.
module ObjectSpace
  @__finalizers = {}
  def self.define_finalizer(obj, callable = nil, &blk)
    callable ||= blk
    raise ArgumentError, "wrong type argument #{callable.class} (should be callable)" unless callable.respond_to?(:call)
    raise ArgumentError, "cannot define finalizer for #{obj.class}" if obj.nil? || obj == true || obj == false || obj.is_a?(Integer) || obj.is_a?(Symbol) || obj.is_a?(Float)
    (@__finalizers[obj.object_id] ||= [obj.class, []])[1] << callable
    [0, callable]
  end
  def self.undefine_finalizer(obj)
    @__finalizers.delete(obj.object_id)
    obj
  end
  def self.garbage_collect(*)
    GC.start
    __run_finalizers(false)
    nil
  end
  def self.__run_finalizers(all)
    @__finalizers.keys.each do |id|
      klass, procs = @__finalizers[id]
      gone = all || begin
        o = _id2ref(id)
        !o.instance_of?(klass)
      rescue RangeError
        true
      end
      next unless gone
      @__finalizers.delete(id)
      procs.each { |pr| pr.call(id) }
    end
  end
end
at_exit { ObjectSpace.__run_finalizers(true) } if respond_to?(:at_exit, true)
